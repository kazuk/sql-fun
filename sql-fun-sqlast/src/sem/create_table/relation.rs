//! Resolve relation declarations against the effective row before catalog publication.
use crate::{
    ast::{
        AlterDefinition, AlterOperation, ColumnConstraint as SyntaxConstraint, CommitAction, Expr,
        IndexExpression, PartitionBound, PartitionDatum, PostgresAlterCommand, Table, TableExtras,
    },
    catalog_objects::Table as CatalogTable,
    context::{ParseContext, dependency::DependencyIdentity},
    names::{AliasName, ColumnName, ConstraintName, FullName, OperatorName, TableName},
    sem::{
        AlterObjSubCommand, AnalysisError, AnalysisProblem, ArithExpr, CheckConstraint,
        ColumnCollection, ColumnConstraint, ColumnConstraintTrait, ColumnDefinition,
        ColumnNullabilityConstraint, ColumnReferenceExpr, ColumnRename, CommonType, Constraint,
        ConstraintNames, CreateTable, DeclarationCollation, DistinctExpr, ForeignTableDefinition,
        ForeignTableId, IndexId, IndexStorageChange, IndexStorageParameter, OperatorClassId,
        PartitionIndexPlan, ScalarAnalysisContext, SemScalarExpr, SemanticVisitor,
        SemanticVisitorMut, SourcePathWithSpan, TableExpression, TableId, TriggerGranularity,
        TriggerIdentity, TypeReference, WithTypmod,
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;
use std::{borrow::Cow, collections::HashSet};

/// An analyzed RANGE endpoint component. Expressions are never evaluated.
#[derive(Debug, Clone, Copy)]
pub enum RangeComponent<'a> {
    /// Unbounded below.
    MinValue,
    /// Unbounded above.
    MaxValue,
    /// An expression resolved against the corresponding key type.
    Expression(&'a SemScalarExpr),
}

/// Partition bound structure, preserving expression order and sentinel positions.
#[derive(Debug, Clone)]
pub enum TablePartitionBound<'a> {
    /// DEFAULT partition.
    Default,
    /// LIST expressions in declaration order.
    List(Vec<&'a SemScalarExpr>),
    /// Lower and upper RANGE tuples.
    Range(Vec<RangeComponent<'a>>, Vec<RangeComponent<'a>>),
    /// HASH modulus and remainder.
    Hash(i32, i32),
}

impl<'a> RangeComponent<'a> {
    // Each key compares strictly unless all preceding keys matched. A trailing
    // sentinel decides whether equality at the preceding key is sufficient.
    fn endpoint(
        keys: &[SemScalarExpr],
        tuple: &[Self],
        lower: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<SemScalarExpr>, AnalysisError> {
        let mut suffix = None;
        let mut inclusive = lower;
        for (key, component) in keys.iter().zip(tuple).rev() {
            let Self::Expression(value) = component else {
                inclusive = matches!(component, Self::MinValue) == lower;
                continue;
            };
            let compare = |op: &str, context: &mut _| {
                ArithExpr::build_op(
                    context,
                    &OperatorName::from_parts(None, op),
                    Some(key.clone()),
                    Some((*value).clone()),
                )
                .map(|(expr, _)| expr)
            };
            let op = match (lower, inclusive && suffix.is_none()) {
                (true, true) => ">=",
                (true, false) => ">",
                (false, true) => "<=",
                (false, false) => "<",
            };
            let strict = compare(op, context)?;
            suffix = Some(if let Some(rest) = suffix {
                let equal = compare("=", context)?;
                SemScalarExpr::logical_or(&[strict, SemScalarExpr::logical_and(&[equal, rest])])
            } else {
                strict
            });
        }
        Ok(suffix)
    }

    const fn min_value() -> Self {
        Self::MinValue
    }
    const fn max_value() -> Self {
        Self::MaxValue
    }
    const fn expression(value: &'a SemScalarExpr) -> Self {
        Self::Expression(value)
    }
    fn tuple(
        data: &[PartitionDatum],
        values: &mut impl Iterator<Item = &'a SemScalarExpr>,
    ) -> Option<Vec<Self>> {
        data.iter()
            .map(|d| match d {
                PartitionDatum::Min => Some(Self::min_value()),
                PartitionDatum::Max => Some(Self::max_value()),
                PartitionDatum::Value(_) => values.next().map(Self::expression),
            })
            .collect()
    }
}

impl<'a> TablePartitionBound<'a> {
    const fn default_partition() -> Self {
        Self::Default
    }
    const fn list(values: Vec<&'a SemScalarExpr>) -> Self {
        Self::List(values)
    }
    const fn range(lower: Vec<RangeComponent<'a>>, upper: Vec<RangeComponent<'a>>) -> Self {
        Self::Range(lower, upper)
    }
    const fn hash(modulus: i32, remainder: i32) -> Self {
        Self::Hash(modulus, remainder)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Strategy {
    List,
    Range,
    Hash,
}
impl Strategy {
    const fn list() -> Self {
        Self::List
    }
    const fn range() -> Self {
        Self::Range
    }
    const fn hash() -> Self {
        Self::Hash
    }
    fn parse(name: &str) -> Option<Self> {
        match name {
            "LIST" | "l" => Some(Self::list()),
            "RANGE" | "r" => Some(Self::range()),
            "HASH" | "h" => Some(Self::hash()),
            _ => None,
        }
    }
    const fn name(self) -> &'static str {
        match self {
            Self::List => "LIST",
            Self::Range => "RANGE",
            Self::Hash => "HASH",
        }
    }
    pub(crate) const fn method(self) -> &'static str {
        match self {
            Self::Hash => "hash",
            _ => "btree",
        }
    }
    fn view<'a>(
        self,
        bound: &PartitionBound,
        mut values: impl Iterator<Item = &'a SemScalarExpr>,
    ) -> Option<TablePartitionBound<'a>> {
        match self {
            Self::List => Some(TablePartitionBound::list(values.collect())),
            Self::Hash => Some(TablePartitionBound::hash(
                *bound.modulus(),
                *bound.remainder(),
            )),
            Self::Range => Some(TablePartitionBound::range(
                RangeComponent::tuple(bound.lower(), &mut values)?,
                RangeComponent::tuple(bound.upper(), &mut values)?,
            )),
        }
    }
    fn expressions<'a>(
        self,
        bound: &'a PartitionBound,
        arity: usize,
        failures: &mut Vec<String>,
    ) -> Vec<(usize, &'a Expr)> {
        if *bound.is_default() {
            if self == Self::hash() {
                failures.push("HASH partitions cannot use DEFAULT".into());
            }
            return Vec::new();
        }
        if Self::parse(bound.strategy()) != Some(self) {
            failures.push("partition bound does not match parent strategy".into());
            return Vec::new();
        }
        let mut values = Vec::new();
        match self {
            Self::List => values.extend(bound.list().iter().map(|v| (0, v))),
            Self::Hash => Self::validate_hash(bound, failures),
            Self::Range => {
                for tuple in [bound.lower(), bound.upper()] {
                    Self::range_tuple(tuple, arity, failures, &mut values);
                }
            }
        }
        values
    }
    fn validate_hash(bound: &PartitionBound, failures: &mut Vec<String>) {
        if *bound.modulus() <= 0 || !(0..*bound.modulus()).contains(bound.remainder()) {
            failures.push("invalid hash partition modulus or remainder".into());
        }
    }
    fn range_tuple<'a>(
        tuple: &'a [PartitionDatum],
        arity: usize,
        failures: &mut Vec<String>,
        values: &mut Vec<(usize, &'a Expr)>,
    ) {
        if tuple.len() != arity {
            failures.push("wrong number of partition bound values".into());
        }
        let mut marker = None;
        for (i, d) in tuple.iter().enumerate() {
            if marker.is_some_and(|m| m != std::mem::discriminant(d)) {
                failures.push("inconsistent MINVALUE or MAXVALUE suffix".into());
            }
            match d {
                PartitionDatum::Value(v) => values.push((i, v)),
                _ => marker = Some(std::mem::discriminant(d)),
            }
        }
    }
}

struct PartitionExpression<'a, C> {
    context: &'a C,
    columns: Option<&'a ColumnCollection>,
    valid: bool,
}
impl<'a, C: ParseContext> PartitionExpression<'a, C> {
    fn accepts(
        expr: &SemScalarExpr,
        context: &'a C,
        columns: Option<&'a ColumnCollection>,
    ) -> Result<bool, AnalysisError> {
        let mut validator = Self {
            context,
            columns,
            valid: true,
        };
        expr.visit(&mut validator)?;
        Ok(validator.valid)
    }
}
impl<C: ParseContext> SemanticVisitor for PartitionExpression<'_, C> {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn enter_query(&mut self) {
        self.valid = false;
    }
    fn expression(&mut self, expr: &SemScalarExpr) -> Result<(), AnalysisError> {
        self.valid &= expr.permits_schema_default(self.context);
        if let SemScalarExpr::ColumnRef(reference) = expr {
            self.valid &= self.columns.is_some_and(|columns| {
                columns
                    .get_column_def(reference.get_column_name())
                    .is_some_and(|c| !c.has_generation())
            });
        }
        Ok(())
    }
}

/// Facts that cannot be recovered from the current direct parent links.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InheritedDeclarations {
    columns: HashSet<ColumnName>,
    checks: HashSet<ConstraintName>,
    required: HashSet<ColumnName>,
}

impl InheritanceSource<'_> {
    pub(crate) fn can_merge_inherited(
        child: &ColumnDefinition,
        parent: &ColumnDefinition,
        context: &impl ParseContext,
    ) -> bool {
        same_attribute(
            child,
            parent.get_type(),
            parent.requested_type(),
            parent.declaration_collation(),
            context,
        )
    }
}

pub(crate) struct InheritanceSource<'a> {
    name: &'a FullName,
    parents: &'a [DependencyIdentity],
    columns: &'a ColumnCollection,
    checks: Vec<&'a CheckConstraint>,
    origins: Option<&'a InheritedDeclarations>,
}

impl<'a> InheritanceSource<'a> {
    pub(crate) const fn name(&self) -> &FullName {
        self.name
    }
    pub(crate) const fn columns(&self) -> &ColumnCollection {
        self.columns
    }
    pub(crate) const fn parents(&self) -> &[DependencyIdentity] {
        self.parents
    }
    pub(crate) const fn origins(&self) -> Option<&InheritedDeclarations> {
        self.origins
    }

    pub(crate) fn get(context: &'a impl ParseContext, id: &DependencyIdentity) -> Option<Self> {
        match id {
            DependencyIdentity::Table(id) => {
                let (name, table) = context.get_table_by_id(*id)?;
                Some(Self {
                    name,
                    parents: if table.partition_parent().is_some() {
                        &[]
                    } else {
                        table.parents()
                    },
                    columns: table.declared_columns(),
                    checks: table.checks().collect(),
                    origins: table.definition().origins(),
                })
            }
            DependencyIdentity::ForeignTable(id) => {
                let binding = context.foreign_table_binding(*id)?;
                let table = binding.definition();
                Some(Self {
                    name: binding.name(),
                    parents: table.parents(),
                    columns: table.columns(),
                    checks: table.checks().iter().collect(),
                    origins: Some(table.origins()),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn check(&self, name: &ConstraintName) -> Option<&CheckConstraint> {
        self.checks
            .iter()
            .copied()
            .find(|c| c.name() == name.as_str() && !c.no_inherit())
    }

    pub(crate) fn required(&self, name: &ColumnName) -> bool {
        self.columns
            .get_column_def(name)
            .is_some_and(|c| c.has_inheritable_not_null())
    }
}

impl InheritedDeclarations {
    pub(crate) fn inherit_column(&mut self, name: &ColumnName) {
        self.columns.insert(name.clone());
    }
    pub(crate) fn inherit_required(&mut self, name: &ColumnName) {
        self.required.insert(name.clone());
    }
    pub(crate) fn localize(&mut self, name: &ColumnName) {
        self.columns.remove(name);
    }
    pub(crate) fn localize_required(&mut self, name: &ColumnName) {
        self.required.remove(name);
    }
    pub(crate) fn inherited_column(&self, name: &ColumnName) -> bool {
        self.columns.contains(name)
    }
    pub(crate) fn inherited_required(&self, name: &ColumnName) -> bool {
        self.required.contains(name)
    }
    pub(crate) fn inherit_check(&mut self, name: &ConstraintName) {
        self.checks.insert(name.to_owned());
    }
    pub(crate) fn release_check(&mut self, name: &ConstraintName) -> bool {
        self.checks.remove(name)
    }

    pub(crate) fn retain_sources(
        &mut self,
        parents: &[DependencyIdentity],
        context: &impl ParseContext,
    ) {
        let sources = parents
            .iter()
            .filter_map(|id| InheritanceSource::get(context, id))
            .collect::<Vec<_>>();
        self.columns
            .retain(|name| sources.iter().any(|p| p.columns.has_column(name)));
        self.required
            .retain(|name| sources.iter().any(|p| p.required(name)));
        self.checks
            .retain(|name| sources.iter().any(|p| p.check(name).is_some()));
    }

    pub(crate) fn rename_check(&mut self, old: &ConstraintName, new: &ConstraintName) {
        if self.checks.remove(old) {
            self.checks.insert(new.to_owned());
        }
    }

    pub(crate) fn rename(&mut self, rename: &ColumnRename) {
        if self.required.remove(rename.requested()) {
            self.required.insert(rename.destination().clone());
        }
        if self.columns.remove(rename.requested()) {
            self.columns.insert(rename.destination().clone());
        }
    }

    pub(crate) fn remove(&mut self, name: &ColumnName) {
        self.columns.remove(name);
        self.required.remove(name);
    }

    pub(crate) fn from_columns(inherited: &ColumnCollection, local: &ColumnCollection) -> Self {
        let columns = inherited
            .named_columns()
            .filter(|(name, _)| !local.has_column(name))
            .map(|(name, _)| name.clone())
            .collect();
        let required = inherited
            .named_columns()
            .filter(|(name, column)| {
                column.has_inheritable_not_null()
                    && !local
                        .get_column_def(name)
                        .is_some_and(ColumnDefinition::has_inheritable_not_null)
            })
            .map(|(name, _)| name.clone())
            .collect();
        Self {
            columns,
            required,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Relation {
    inherited: InheritedDeclarations,
    foreign_alter_sources: Vec<SourcePathWithSpan>,
    parents: Vec<DependencyIdentity>,
    of_type: Option<TypeReference>,
    unlogged: bool,
    on_commit: Option<CommitAction>,
    tablespace: Option<String>,
    options: Vec<IndexStorageParameter>,
    strategy: Option<Strategy>,
    keys: Vec<TableExpression>,
    modifiers: Vec<KeyModifiers>,
    bound: Option<PartitionBound>,
    values: Vec<TableExpression>,
    failures: Vec<String>,
}

#[derive(Clone, Debug)]
struct KeyModifiers {
    collation: Option<FullName>,
    operator_class: Option<FullName>,
    operator_class_id: Option<OperatorClassId>,
}

impl KeyModifiers {
    fn resolve(
        key: &IndexExpression,
        strategy: Strategy,
        context: &impl ParseContext,
        failures: &mut Vec<String>,
    ) -> Result<Self, AnalysisError> {
        let mut result = Self {
            collation: None,
            operator_class: None,
            operator_class_id: None,
        };
        if !key.collation().is_empty() {
            let name = FullName::from_ast_name(key.collation())?;
            result.collation = context.lookup_collation(&name).resolved_name().cloned();
            if result.collation.is_none() {
                failures.push(format!("unknown partition collation {name}"));
            }
        }
        if !key.operator_class().is_empty() {
            let name = FullName::from_ast_name(key.operator_class())?;
            result.operator_class = context
                .lookup_operator_class(&name, strategy.method())
                .resolved_name()
                .cloned();
            if let Some(name) = &result.operator_class {
                result.operator_class_id = context.operator_class_id(name, strategy.method());
            }
            if result.operator_class.is_none() {
                failures.push(format!("unknown partition operator class {name}"));
            }
        }
        Ok(result)
    }
}

impl Relation {
    pub(super) const fn origins_mut(&mut self) -> &mut InheritedDeclarations {
        &mut self.inherited
    }

    pub(crate) const fn valid(&self) -> bool {
        self.failures.is_empty()
    }
    pub(crate) fn parent_ids(&self) -> &[DependencyIdentity] {
        &self.parents
    }
    pub(crate) fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        let bound = self.bound.as_ref()?;
        if *bound.is_default() {
            return Some(TablePartitionBound::default_partition());
        }
        Strategy::parse(bound.strategy())?.view(bound, self.bound_values())
    }
    pub(crate) fn bound_values(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.values.iter().map(TableExpression::expression)
    }
    pub(super) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.keys.iter_mut().chain(&mut self.values)
    }
    fn resolve_options(
        &mut self,
        ast: &Table,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let extras = ast.extras();
        self.unlogged = *extras.unlogged();
        self.on_commit = *extras.on_commit();
        self.tablespace.clone_from(extras.tablespace());
        self.options = IndexStorageParameter::from_ast_list(ast.options())?;
        if !ast.temporary() && !matches!(self.on_commit, None | Some(CommitAction::None)) {
            self.failures
                .push("ON COMMIT requires a temporary table".into());
        }
        if ast.is_partitioned()
            && ast.access_method().is_some()
            && context.postgres_version().is_some_and(|v| v.major() < 17)
        {
            self.failures
                .push("partitioned tables require PostgreSQL 17 or later for USING".into());
        }
        if ast.is_partitioned() && !self.options.is_empty() {
            self.failures
                .push("partitioned tables cannot specify storage parameters".into());
        }
        for (i, option) in self.options.iter().enumerate() {
            if self.options[..i].iter().any(|prior| {
                prior.name() == option.name() && prior.namespace() == option.namespace()
            }) {
                self.failures
                    .push(format!("duplicate storage parameter {}", option.name()));
            }
        }
        Ok(())
    }
    fn typed_columns(
        &mut self,
        extras: &TableExtras,
        context: &impl ParseContext,
    ) -> Result<ColumnCollection, AnalysisError> {
        if let Some(ty) = extras.of_type() {
            if !extras.inherits().is_empty() {
                self.failures.push("typed tables cannot inherit".into());
            }
            self.of_type = context.resolve_bound_type(&TypeReference::from_ast(ty)?);
            if let Some(reference) = &self.of_type
                && reference.is_array() != Some(true)
                && let Some(definition) = reference.definition_from_catalog(context)
                && let Some(columns) = definition.typed_table_columns()
            {
                return Ok(columns);
            }
            self.failures.push("OF requires a composite type".into());
        }
        Ok(ColumnCollection::default())
    }
}

#[cfg(test)]
mod typed_column_tests {
    use crate::{
        context::BaseParseContext,
        names::{ColumnName, FullName, TableName},
        sem::TypeReference,
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[test]
    fn typed_columns_keep_their_declarations_after_dropping_the_source_type()
    -> testresult::TestResult {
        let mut dump = test_helpers::declaration_collation_context(Some(true));
        for sql in [
            r#"CREATE TYPE public.shape AS (a varchar(4) COLLATE "collation.schema"."Mixed.Name", b integer)"#,
            "CREATE TABLE public.items OF public.shape",
        ] {
            dump = apply_ownership_sql(dump, sql)?.into_context();
        }
        for attached in [true, false] {
            if !attached {
                dump = apply_ownership_sql(dump, "ALTER TABLE public.items NOT OF")?.into_context();
                dump = apply_ownership_sql(dump, "DROP TYPE public.shape")?.into_context();
            }
            assert!(dump.problems().is_empty(), "{:?}", dump.problems());
            let table = dump
                .get_table(&TableName::from(FullName::with_schema("public", "items")))
                .unwrap();
            assert_eq!(table.of_type().is_some(), attached);
            let a = table.get_column_def(&ColumnName::from("a")).unwrap();
            assert!(dump.same_catalog_type(
                a.get_type().unwrap(),
                &TypeReference::from_master_type_name("varchar")
            ));
            assert_eq!(a.requested_type().unwrap().typmod(), Some(8));
            assert_eq!(
                a.declaration_collation().lookup().unwrap().resolved_name(),
                Some(&FullName::with_schema("collation.schema", "Mixed.Name"))
            );
            let b = table.get_column_def(&ColumnName::from("b")).unwrap();
            assert!(b.requested_type().unwrap().typmod().is_none());
            assert!(b.declaration_collation().lookup().is_none());
        }
        Ok(())
    }
}

impl Relation {
    fn resolve_bounds(
        &mut self,
        strategy: Strategy,
        key_types: &[Option<TypeReference>],
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let Some(bound) = &self.bound else {
            return Ok(());
        };
        let values = strategy.expressions(bound, key_types.len(), &mut self.failures);
        for (i, syntax) in values {
            let expr =
                SemScalarExpr::from_ast_in(syntax, context, &ScalarAnalysisContext::default())?;
            if !PartitionExpression::accepts(&expr, context, None)? {
                self.failures
                    .push("invalid partition bound expression".into());
            }
            if let Some(Some(target)) = key_types.get(i)
                && let Some(source) = SemScalarExpr::common_type_input(&expr)
                && source != CommonType::unknown()
                && source.assignment_match_context(target, context).is_none()
            {
                self.failures
                    .push("partition bound type does not match partition key".into());
            }
            self.values.push(expr.into());
        }
        Ok(())
    }
}

/// Source bindings before destination-specific overrides and row rebinding.
/// Both table kinds can supply their common `TableExtras` without publishing a table.
#[derive(Default, Debug, derive_getters::Getters)]
pub(crate) struct InheritedRow {
    columns: ColumnCollection,
    checks: Vec<CheckConstraint>,
    constraints: Vec<Constraint>,
    relation: Relation,
}

impl ColumnCollection {
    fn prepare_inherited_declaration(
        &mut self,
        name: &ColumnName,
        overrides: &[ColumnName],
    ) -> Result<&mut ColumnDefinition, String> {
        let column = self
            .get_column_mut(name)
            .ok_or_else(|| format!("unknown inherited column {name}"))?;
        if overrides.contains(name) {
            column.replace_default(None);
        }
        Ok(column)
    }
}

impl InheritedRow {
    fn apply_inherited_declarations(
        columns: &mut ColumnCollection,
        ast: &Table,
        table: &TableName,
        overrides: &[ColumnName],
        failures: &mut Vec<String>,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut seen = HashSet::new();
        for syntax in ast.columns() {
            if !seen.insert(syntax.name()) {
                failures.push(format!("duplicate column {}", syntax.name()));
                continue;
            }
            let name = ColumnName::from(syntax.name().as_str());
            match columns.prepare_inherited_declaration(&name, overrides) {
                Ok(column) => {
                    ColumnDefinition::resolve_ast_constraints(
                        syntax, context, table, &name, column,
                    )?;
                }
                Err(problem) => failures.push(problem),
            }
        }
        Ok(())
    }

    fn default_overrides(ast: &Table) -> Vec<ColumnName> {
        ast.columns()
            .iter()
            .filter(|c| {
                c.constraints()
                    .iter()
                    .any(|c| matches!(c.constraint(), SyntaxConstraint::Default(_)))
            })
            .map(|c| ColumnName::from(c.name().as_str()))
            .collect()
    }

    pub(crate) fn resolve(
        extras: &TableExtras,
        temporary: bool,
        overrides: &[ColumnName],
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut row = Self::default();
        row.relation.bound.clone_from(extras.partition_bound());
        if row.relation.bound.is_some() {
            row.partition(extras, temporary, context)?;
        } else {
            row.columns = row.relation.typed_columns(extras, context)?;
            if extras.partition_spec().is_some() && !extras.inherits().is_empty() {
                row.relation
                    .failures
                    .push("a partitioned table cannot use INHERITS".into());
            }
            for syntax in extras.inherits() {
                let requested = FullName::from_ast_name(syntax)?;
                row.inherit_parent(&requested, temporary, overrides, context);
            }
        }
        Ok(row)
    }

    fn partition(
        &mut self,
        extras: &TableExtras,
        temporary: bool,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let [syntax] = extras.inherits().as_slice() else {
            self.relation
                .failures
                .push("PARTITION OF requires one parent".into());
            return Ok(());
        };
        let requested = FullName::from_ast_name(syntax)?;
        let Some(key) = context.resolve_relation_name(&requested) else {
            self.relation
                .failures
                .push(format!("relation {requested} does not exist"));
            return Ok(());
        };
        let Some(parent) = context.get_table_impl(&key) else {
            self.relation
                .failures
                .push(format!("invalid partition parent {key}"));
            return Ok(());
        };
        let Some(strategy) = parent.partition_strategy_kind() else {
            self.relation
                .failures
                .push(format!("invalid partition parent {key}"));
            return Ok(());
        };
        if self
            .relation
            .bound
            .as_ref()
            .is_some_and(|b| *b.is_default())
            && parent.has_default_partition(context)
        {
            self.relation
                .failures
                .push("multiple default partitions".into());
        }
        if parent.temporary() != temporary {
            self.relation
                .failures
                .push("incompatible parent persistence".into());
        }
        self.copy_source(
            DependencyIdentity::table(parent.id()),
            parent.declared_columns(),
            parent.checks(),
            &[],
        );
        self.partition_constraints(parent);
        let types = parent
            .partition_keys()
            .map(SemScalarExpr::get_type)
            .collect::<Vec<_>>();
        self.relation.resolve_bounds(strategy, &types, context)
    }

    fn inherit_parent(
        &mut self,
        requested: &FullName,
        temporary: bool,
        overrides: &[ColumnName],
        context: &impl ParseContext,
    ) {
        let Some(key) = context.resolve_relation_name(requested) else {
            self.relation
                .failures
                .push(format!("relation {requested} does not exist"));
            return;
        };
        if let Some(parent) = context.get_table_impl(&key) {
            if parent.is_partitioned() || parent.is_partition() || parent.temporary() && !temporary
            {
                self.relation
                    .failures
                    .push(format!("invalid inheritance parent {key}"));
                return;
            }
            self.copy_source(
                DependencyIdentity::table(parent.id()),
                parent.declared_columns(),
                parent.checks(),
                overrides,
            );
        } else if let Some(parent) = context.foreign_table(&key) {
            self.copy_source(
                DependencyIdentity::ForeignTable(parent.id()),
                parent.columns(),
                parent.checks().iter(),
                overrides,
            );
        } else {
            self.relation
                .failures
                .push(format!("invalid inheritance parent {key}"));
        }
    }

    fn copy_source<'a>(
        &mut self,
        id: DependencyIdentity,
        source: &ColumnCollection,
        checks: impl Iterator<Item = &'a CheckConstraint>,
        overrides: &[ColumnName],
    ) {
        if self.relation.parents.contains(&id) {
            self.relation
                .failures
                .push("duplicate inheritance parent".into());
            return;
        }
        self.relation.parents.push(id);
        self.relation
            .failures
            .extend(self.columns.copy_foreign_columns(source, None, overrides));
        self.checks
            .extend(checks.filter(|c| !c.no_inherit()).cloned());
        self.checks
            .extend(inline_checks(source).filter(|c| !c.no_inherit()));
    }

    fn partition_constraints(&mut self, parent: &CatalogTable) {
        for (name, column) in parent.declared_columns().named_columns() {
            if let Some(identity) = column.identity_constraint()
                && let Some(child) = self.columns.get_column_mut(name)
            {
                child.push_constraint(ColumnConstraint::identity(identity.clone()));
            }
        }
        self.constraints
            .extend(parent.foreign_keys().map(Constraint::foreign));
    }
}
impl CreateTable {
    pub(super) fn set_unlogged(&mut self, value: bool) {
        self.relation.get_or_insert_with(Box::default).unlogged = value;
    }

    pub(in crate::sem) fn set_tablespace(&mut self, name: &str) {
        self.relation.get_or_insert_with(Box::default).tablespace = Some(name.to_owned());
    }

    pub(super) fn change_storage(&mut self, change: &IndexStorageChange) {
        let options = &mut self.relation.get_or_insert_with(Box::default).options;
        for parameter in change.parameters() {
            let position = options.iter().position(|old| {
                old.namespace() == parameter.namespace() && old.name() == parameter.name()
            });
            match (position, change.is_reset()) {
                (Some(i), true) => {
                    options.remove(i);
                }
                (Some(i), false) => options[i] = parameter.clone(),
                (None, false) => options.push(parameter.clone()),
                (None, true) => (),
            }
        }
    }

    pub(crate) fn partition_expressions(&self) -> impl Iterator<Item = &TableExpression> {
        self.relation
            .iter()
            .flat_map(|r| r.keys.iter().chain(&r.values))
    }
    /// Parent identities, including foreign parents, in declaration order.
    pub fn parents(&self) -> &[DependencyIdentity] {
        self.relation.as_deref().map_or(&[], Relation::parent_ids)
    }
    /// Bound partition keys in declaration order.
    pub fn partition_keys(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.relation
            .iter()
            .flat_map(|r| r.keys.iter().map(TableExpression::expression))
    }
    /// Explicit collation and operator class for each partition key.
    pub fn partition_key_modifiers(
        &self,
    ) -> impl Iterator<Item = (Option<&FullName>, Option<&FullName>)> {
        self.relation.iter().flat_map(|r| {
            r.modifiers
                .iter()
                .map(|key| (key.collation.as_ref(), key.operator_class.as_ref()))
        })
    }
    pub(crate) fn partition_class_dependencies(
        &self,
    ) -> impl Iterator<Item = Option<DependencyIdentity>> + '_ {
        self.relation.iter().flat_map(|relation| {
            relation.modifiers.iter().map(|modifier| {
                if let Some(id) = modifier.operator_class_id {
                    Some(DependencyIdentity::BoundOperatorClass(id))
                } else {
                    Some(DependencyIdentity::OperatorClass(
                        modifier.operator_class.clone()?,
                        relation.strategy?.method().into(),
                    ))
                }
            })
        })
    }

    pub(crate) fn partition_modifier_dependencies(&self) -> Vec<DependencyIdentity> {
        let mut targets = Vec::new();
        for ((collation, _), class) in self
            .partition_key_modifiers()
            .zip(self.partition_class_dependencies())
        {
            if let Some(name) = collation {
                targets.push(DependencyIdentity::collation(name));
            }
            targets.extend(class);
        }
        targets
    }
    /// Inspect the supplied bound without comparing or folding expression values.
    pub fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        self.relation.as_ref()?.partition_bound()
    }
    /// Analyzed bound expressions in LIST order or lower then upper RANGE order.
    pub fn partition_bound_expressions(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.relation.iter().flat_map(|r| r.bound_values())
    }
    /// Explicit transaction-end action, if supplied.
    pub fn on_commit_action(&self) -> Option<&'static str> {
        match self.relation.as_ref()?.on_commit? {
            CommitAction::None => None,
            CommitAction::DeleteRows => Some("DELETE ROWS"),
            CommitAction::PreserveRows => Some("PRESERVE ROWS"),
            CommitAction::Drop => Some("DROP"),
        }
    }
    /// Explicit UNLOGGED persistence.
    pub fn is_unlogged(&self) -> bool {
        self.relation.as_ref().is_some_and(|r| r.unlogged)
    }
    /// Explicit tablespace, if supplied.
    pub fn tablespace(&self) -> Option<&str> {
        self.relation.as_ref()?.tablespace.as_deref()
    }
    /// Storage parameters in declaration order.
    pub fn storage_parameters(&self) -> &[IndexStorageParameter] {
        self.relation.as_ref().map_or(&[], |r| &r.options)
    }
    /// Partitioning strategy of this table, independent of its parent.
    pub fn partition_strategy(&self) -> Option<&str> {
        self.relation.as_ref()?.strategy.map(Strategy::name)
    }
    /// Composite type supplied by OF.
    pub fn of_type(&self) -> Option<&TypeReference> {
        self.relation.as_ref()?.of_type.as_ref()
    }

    pub(super) fn resolve_relation(
        &mut self,
        ast: &Table,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let extras = ast.extras();
        if !ast.is_partitioned()
            && !ast.is_partition()
            && extras.inherits().is_empty()
            && extras.of_type().is_none()
            && !extras.unlogged()
            && extras.tablespace().is_none()
            && matches!(extras.on_commit(), None | Some(CommitAction::None))
            && ast.options().is_empty()
        {
            return Ok(());
        }
        let mut relation =
            if ast.is_partition() || !extras.inherits().is_empty() || extras.of_type().is_some() {
                self.inherit(ast, context)?
            } else {
                Relation::default()
            };
        relation.resolve_options(ast, context)?;
        self.resolve_partition_keys(ast, context, &mut relation)?;
        for message in &relation.failures {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                message,
            ))?;
        }
        self.relation = Some(Box::new(relation));
        Ok(())
    }
    fn resolve_partition_keys(
        &self,
        ast: &Table,
        context: &mut impl ParseContext,
        relation: &mut Relation,
    ) -> Result<(), AnalysisError> {
        if let Some(spec) = ast.extras().partition_spec() {
            let strategy = Strategy::parse(spec.strategy())
                .ok_or_else(|| AnalysisError::unexpected_input_error("partition strategy"))?;
            relation.strategy = Some(strategy);
            if strategy == Strategy::list() && spec.keys().len() != 1 {
                relation
                    .failures
                    .push("LIST requires exactly one partition key".into());
            }
            let target =
                TableName::from(context.creation_name(self.name.full_name(), ast.temporary())?);
            let scope =
                ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), &target);
            for key in spec.keys() {
                let expr = if let Some(name) = key.name() {
                    scope
                        .resolve_column(context, None, &ColumnName::from(name.as_str()))?
                        .0
                } else if let Some(expr) = key.expression() {
                    SemScalarExpr::from_ast_in(expr, context, &scope)?
                } else {
                    return AnalysisError::raise_unexpected_input("partition key");
                };
                if !expr.check_references_resolved() || expr.get_type().is_none() {
                    relation.failures.push("unresolved partition key".into());
                }
                relation.modifiers.push(KeyModifiers::resolve(
                    key,
                    strategy,
                    context,
                    &mut relation.failures,
                )?);
                relation.keys.push(expr.into());
            }
        }
        Ok(())
    }
    pub(super) fn validate_partition_constraints(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let conflict = self.partition_check_conflict(context)?;
        let Some(relation) = &mut self.relation else {
            return Ok(());
        };
        if let Some(message) = conflict {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                &message,
            ))?;
            relation.failures.push(message);
        }
        if relation.strategy.is_none() {
            return Ok(());
        }
        for key in &relation.keys {
            if !PartitionExpression::accepts(key.expression(), context, Some(&self.columns))? {
                let message = "invalid partition key expression or generated column reference";
                relation.failures.push(message.into());
                context.report_analysis_problem(AnalysisProblem::query_analysis(
                    QueryAnalysisStage::Analysis,
                    message,
                ))?;
            }
        }
        for constraint in self.constraints.values() {
            let columns = constraint.unique_key_columns();
            if !columns.is_empty()
                && relation.keys.iter().any(|k| {
                    let Some(column) = k.expression().table_column_reference() else {
                        return true;
                    };
                    column
                        .bound_column()
                        .is_none_or(|name| !columns.contains(name))
                })
            {
                let message = "unique constraints must include every partition key column";
                relation.failures.push(message.to_owned());
                context.report_analysis_problem(AnalysisProblem::query_analysis(
                    QueryAnalysisStage::Analysis,
                    message,
                ))?;
            }
        }
        Ok(())
    }
    fn inherit(
        &mut self,
        ast: &Table,
        context: &mut impl ParseContext,
    ) -> Result<Relation, AnalysisError> {
        let overrides = InheritedRow::default_overrides(ast);
        let InheritedRow {
            mut columns,
            checks,
            constraints,
            mut relation,
        } = InheritedRow::resolve(ast.extras(), ast.temporary(), &overrides, context)?;
        if ast.is_partition() {
            // The copied row supplies the shape. Nullability follows the current
            // ancestry, while declarations below belong to the child itself.
            for column in &mut columns.0 {
                column.clear_partition_nullability();
            }
        }
        for constraint in constraints {
            self.record_declared_constraint(&constraint)?;
        }
        if ast.is_partition() || ast.extras().of_type().is_some() {
            InheritedRow::apply_inherited_declarations(
                &mut columns,
                ast,
                &self.name,
                &overrides,
                &mut relation.failures,
                context,
            )?;
        } else {
            relation.inherited = InheritedDeclarations::from_columns(&columns, &self.columns);
            columns.merge_foreign_declarations(
                std::mem::take(&mut self.columns),
                &overrides,
                &mut relation.failures,
            );
        }
        self.columns = columns;
        // Ordinary partitions read CHECK constraints through the live ancestry. Keep the
        // shared source complete for other consumers, including foreign tables.
        let checks = if ast.is_partition() {
            Vec::new()
        } else {
            checks
        };
        self.bind_inherited_expressions(ast, context, &mut relation, checks)?;
        Ok(relation)
    }

    fn bind_inherited_expressions(
        &mut self,
        ast: &Table,
        context: &mut impl ParseContext,
        relation: &mut Relation,
        checks: Vec<CheckConstraint>,
    ) -> Result<(), AnalysisError> {
        let target =
            TableName::from(context.creation_name(self.name.full_name(), ast.temporary())?);
        let scope =
            ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), &target);
        let mut row = ChildRow {
            scope: &scope,
            context,
        };
        for expression in self.columns.expressions_mut() {
            expression.edit().walk(&mut row)?;
        }
        for mut check in checks {
            check.bind_child(self.id());
            check.walk(&mut row)?;
            if self.checks().any(|c| c.same_inherited_check(&check)) {
                continue;
            }
            if !check.name().is_empty() && self.has_constraint_name(check.name()) {
                relation
                    .failures
                    .push(format!("conflicting inherited check {}", check.name()));
                continue;
            }
            relation
                .inherited
                .inherit_check(&ConstraintName::from(check.name()));
            self.record_declared_constraint(&Constraint::check(&check))?;
        }
        Ok(())
    }
}

struct ChildRow<'a, C> {
    scope: &'a ScalarAnalysisContext<'a>,
    context: &'a mut C,
}
impl<C: ParseContext> SemanticVisitorMut for ChildRow<'_, C> {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn expression(&mut self, expr: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        if let SemScalarExpr::ColumnRef(reference) = expr {
            *expr = self
                .scope
                .resolve_column(self.context, None, reference.get_column_name())?
                .0;
        }
        Ok(())
    }
}

fn inline_checks(columns: &ColumnCollection) -> impl Iterator<Item = CheckConstraint> {
    columns
        .columns()
        .flat_map(|column| column.constraints())
        .filter_map(ColumnConstraint::as_check)
        .map(CheckConstraint::from_foreign_inline)
}

impl InheritanceSource<'_> {
    pub(crate) fn bind_inherited(
        parent: &CheckConstraint,
        owner: &DependencyIdentity,
        context: &impl ParseContext,
    ) -> Result<CheckConstraint, AnalysisError> {
        match owner {
            DependencyIdentity::Table(id) => {
                let (_, table) = context.get_table_by_id(*id).expect("visible child");
                PartitionRow::new(table.definition()).bind(parent.clone())
            }
            DependencyIdentity::ForeignTable(id) => {
                let binding = context
                    .foreign_table_binding(*id)
                    .expect("visible foreign child");
                let table = binding.definition().for_alter_analysis(binding.name());
                let mut check = parent.clone();
                check.bind_foreign_row();
                check.walk(&mut table.destination_row(None))?;
                Ok(check)
            }
            _ => unreachable!("inheritance child"),
        }
    }
}

// Rebind an already validated expression without a diagnostic-producing
// ParseContext. This is also used by read-only frozen catalog lookups.
struct PartitionRow {
    id: TableId,
    alias: AliasName,
    columns: ColumnCollection,
}
impl PartitionRow {
    fn new(table: &CreateTable) -> Self {
        Self {
            id: table.id(),
            alias: AliasName::from(table.name().full_name().name().as_str()),
            columns: table.declared_columns().check_scope_columns(),
        }
    }
    fn merge_check(
        &mut self,
        check: CheckConstraint,
        local: &[CheckConstraint],
        result: &mut Vec<Constraint>,
    ) -> Result<(), AnalysisError> {
        let mut check = self.bind(check)?;
        for existing in result.iter().filter_map(Constraint::as_check).chain(local) {
            if existing.same_inherited_check(&check)
                && !existing.no_inherit()
                && (!check.validated() || existing.validated())
            {
                return Ok(());
            }
            if !check.name().is_empty() && existing.name() == check.name() {
                check.disallow();
            }
        }
        result.push(Constraint::Check(check));
        Ok(())
    }

    fn bind(&mut self, mut check: CheckConstraint) -> Result<CheckConstraint, AnalysisError> {
        check.bind_child(self.id);
        check.walk(self)?;
        Ok(check)
    }
}
impl SemanticVisitorMut for PartitionRow {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn expression(&mut self, expr: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        if let SemScalarExpr::ColumnRef(reference) = expr {
            let name = reference.get_column_name();
            let Some(column) = self.columns.get_column_def(name) else {
                return AnalysisError::raise_unexpected_input("missing partition CHECK column");
            };
            *reference =
                ColumnReferenceExpr::table_column(&self.alias, name, self.id, Some(column), false);
        }
        Ok(())
    }
}

/// Catalog identity of an ALTER TABLE partition target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionChild {
    /// Ordinary or partitioned table.
    Table(TableId),
    /// Foreign leaf partition.
    ForeignTable(ForeignTableId),
}

/// A retained partition request, including unresolved targets.
#[derive(Debug, Clone)]
pub struct PartitionChange {
    requested: FullName,
    parent: Option<TableId>,
    child: Option<PartitionChild>,
    concurrent: bool,
    finalize: bool,
    relation: Relation,
    applicable: bool,
    indexes: PartitionIndexPlan,
}
impl PartitionChange {
    pub(crate) const fn indexes(&self) -> &PartitionIndexPlan {
        &self.indexes
    }

    fn analyze_indexes(
        &mut self,
        parent: &CatalogTable,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        if !self.attach() || self.finalize {
            return Ok(true);
        }
        let Some(PartitionChild::Table(child)) = self.child else {
            return Ok(true);
        };
        let Some((name, table)) = context.get_table_by_id(child) else {
            return AnalysisError::raise_unexpected_none("validated partition");
        };
        let name = name.clone();
        let table = table.clone();
        let Some(plan) = PartitionIndexPlan::analyze(parent, &name, &table, &[], context)? else {
            return Ok(false);
        };
        self.indexes = plan;
        Ok(true)
    }

    /// Requested child before lookup.
    pub const fn requested(&self) -> &FullName {
        &self.requested
    }
    /// Resolved parent identity.
    pub const fn parent(&self) -> Option<TableId> {
        self.parent
    }
    /// Resolved child identity.
    pub const fn child(&self) -> Option<PartitionChild> {
        self.child
    }
    /// Whether CONCURRENTLY was specified.
    pub const fn concurrent(&self) -> bool {
        self.concurrent
    }
    /// Whether this is a FINALIZE request.
    pub const fn finalize(&self) -> bool {
        self.finalize
    }
    /// Whether this is an attachment.
    pub const fn attach(&self) -> bool {
        self.relation.bound.is_some()
    }
    /// Whether static validation succeeded.
    pub const fn applicable(&self) -> bool {
        self.applicable
    }
    pub(crate) fn membership(&self) -> Option<Box<Relation>> {
        if self.attach() {
            let mut relation = self.relation.clone();
            relation.parents.push(DependencyIdentity::Table(
                self.parent.expect("validated parent"),
            ));
            Some(Box::new(relation))
        } else {
            None
        }
    }
    /// Analyzed attachment bound.
    pub fn bound(&self) -> Option<TablePartitionBound<'_>> {
        self.relation.partition_bound()
    }
    fn validate(
        &mut self,
        parent: &CatalogTable,
        child: PartitionChild,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        let Some(strategy) = parent.partition_strategy_kind() else {
            return Ok(Some("table is not partitioned".into()));
        };
        let id = DependencyIdentity::table(parent.id());
        if self.finalize {
            return Ok(None);
        }
        let has_default = parent.has_default_partition(context);
        if !self.attach() {
            let matches = match child {
                PartitionChild::Table(key) => context
                    .get_table_by_id(key)
                    .is_some_and(|(_, t)| t.partition_parent() == Some(&id)),
                PartitionChild::ForeignTable(key) => context
                    .foreign_table_by_id(key)
                    .is_some_and(|t| t.partition_parent() == Some(&id)),
            };
            if !matches {
                return Ok(Some("relation is not a partition of this table".into()));
            }
            if self.concurrent && has_default {
                return Ok(Some(
                    "cannot detach concurrently with a default partition".into(),
                ));
            }
            return Ok(None);
        }
        if let Some(problem) = child.validate_attachment(parent, context)? {
            return Ok(Some(problem));
        }
        for name in parent.triggers().names() {
            if let Some(t) = context.trigger(&TriggerIdentity::on_table(parent.id(), name))
                && t.granularity() == TriggerGranularity::Row
                && child.trigger_conflict(name, context)
            {
                return Ok(Some(format!("trigger {name} already exists on partition")));
            }
        }
        if has_default
            && self
                .relation
                .bound
                .as_ref()
                .is_some_and(|b| *b.is_default())
        {
            return Ok(Some("multiple default partitions".into()));
        }
        let types = parent
            .partition_keys()
            .map(SemScalarExpr::get_type)
            .collect::<Vec<_>>();
        self.relation.resolve_bounds(strategy, &types, context)?;
        Ok(self.relation.failures.first().cloned())
    }
}
impl PartitionChild {
    pub(crate) const fn table(id: TableId) -> Self {
        Self::Table(id)
    }
    pub(crate) const fn foreign_table(id: ForeignTableId) -> Self {
        Self::ForeignTable(id)
    }
    const fn from_dependency(id: &DependencyIdentity) -> Option<Self> {
        match id {
            DependencyIdentity::Table(id) => Some(Self::table(*id)),
            DependencyIdentity::ForeignTable(id) => Some(Self::foreign_table(*id)),
            _ => None,
        }
    }
    fn validate_attachment(
        self,
        parent: &CatalogTable,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        match self {
            Self::Table(key) => {
                let child = context
                    .get_table_by_id(key)
                    .expect("resolved child")
                    .1
                    .clone();
                child.validate_attachment(parent, context)
            }
            Self::ForeignTable(key) => {
                let child = context
                    .foreign_table_by_id(key)
                    .expect("resolved child")
                    .clone();
                child.validate_attachment(parent, context)
            }
        }
    }

    fn trigger_conflict(self, name: &FullName, context: &impl ParseContext) -> bool {
        match self {
            Self::Table(id) => context
                .get_table_by_id(id)
                .is_some_and(|(_, t)| t.partition_trigger_conflict(name, context)),
            Self::ForeignTable(id) => context.foreign_table_binding(id).is_some_and(|t| {
                context
                    .trigger(&TriggerIdentity::postgres(t.name(), name))
                    .is_some()
            }),
        }
    }
}
impl ForeignTableDefinition {
    pub(crate) fn detach_check_for_foreign(
        &self,
        parent: &CreateTable,
        context: &mut impl ParseContext,
    ) -> Result<Option<CheckConstraint>, AnalysisError> {
        let target = TableName::from(self.name().clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns().check_scope_columns()),
            &target,
            None,
        );
        parent.detach_check(
            self.partition_bound(),
            &scope,
            None,
            self.name(),
            context,
            |name| self.checks().iter().any(|check| check.name() == name),
        )
    }

    pub(crate) fn validate_attachment(
        &self,
        parent: &CatalogTable,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        if self.partition_parent().is_some()
            || !self.parents().is_empty()
            || !context
                .inheritance_children(&DependencyIdentity::ForeignTable(self.id()))
                .is_empty()
        {
            return Ok(Some("invalid partition attachment".into()));
        }
        if parent.foreign_keys().next().is_some()
            || parent.catalog_inline_foreign_keys().next().is_some()
        {
            return Ok(Some(
                "foreign key constraints are not supported on foreign tables".into(),
            ));
        }
        if parent.temporary() {
            return Ok(Some("incompatible partition persistence".into()));
        }
        if context
            .indexes_for_table_id(parent.id())
            .into_iter()
            .any(|index| index.is_unique())
        {
            return Ok(Some(
                "cannot attach foreign table to partitioned table with unique indexes".into(),
            ));
        }
        if self
            .columns()
            .named_columns()
            .any(|(name, _)| parent.get_column_def(name).is_none())
        {
            return Ok(Some("partition has additional columns".into()));
        }
        InheritanceChange::validate_foreign(
            self,
            &DependencyIdentity::Table(parent.id()),
            true,
            context,
        )
        .map(|p| p.map(|e| e.to_string()))
    }
}
impl CreateTable {
    pub(crate) fn partition_strategy_kind(&self) -> Option<Strategy> {
        self.relation.as_ref()?.strategy
    }
    pub(super) fn inherit_partition_keys(
        &mut self,
        context: &impl ParseContext,
        names: &mut ConstraintNames,
    ) -> Result<(), AnalysisError> {
        let Some(DependencyIdentity::Table(parent)) = self.partition_parent() else {
            return Ok(());
        };
        let Some((_, table)) = context.get_table_by_id(*parent) else {
            return AnalysisError::raise_unexpected_none("partition parent table");
        };
        let destination = context.creation_name(self.name().full_name(), self.temporary())?;
        let mut indexes = context.indexes_for_table_id(*parent);
        indexes.sort_unstable_by_key(|index| index.id());
        for index in indexes {
            if let Some(owner) = index.owning_constraint()
                && let Some(constraint @ (Constraint::PrimaryKey(_) | Constraint::Unique(_))) =
                    table.catalog_constraint(owner)
            {
                let name = index.partition_name(&destination, Some(constraint), context, |name| {
                    self.catalog_constraint(name.name().as_str()).is_some()
                });
                let name = name.name().as_str();
                let mut constraint = constraint.clone();
                constraint.bind_partition_index(name, IndexId::next(), index.id());
                names.reserve(name);
                self.record_declared_constraint(&constraint)?;
            }
        }
        Ok(())
    }
    pub(crate) fn validate_attachment(
        &self,
        parent: &CatalogTable,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        let id = DependencyIdentity::Table(parent.id());
        if !self.parents().is_empty()
            || !context
                .inheritance_children(&DependencyIdentity::table(self.id()))
                .is_empty()
            || self.of_type().is_some()
            || InheritanceRow::would_cycle(DependencyIdentity::table(self.id()), &id, context)
        {
            return Ok(Some("invalid partition attachment".into()));
        }
        if self.temporary() != parent.temporary() {
            return Ok(Some("incompatible partition persistence".into()));
        }
        if self
            .declared_columns()
            .named_columns()
            .any(|(name, _)| parent.get_column_def(name).is_none())
        {
            return Ok(Some("partition has additional columns".into()));
        }
        self.validate_parent_row(&id, true, context)
    }

    pub(crate) fn attach_foreign_keys(&mut self, parent: &Self) -> Result<(), AnalysisError> {
        for key in parent.foreign_keys() {
            if !self.foreign_keys().any(|other| {
                other.target_table_id() == key.target_table_id()
                    && other.target_columns() == key.target_columns()
                    && other.source_columns() == key.source_columns()
                    && other.delete_action() == key.delete_action()
                    && other.update_action() == key.update_action()
                    && other.delete_columns() == key.delete_columns()
                    && other.match_type() == key.match_type()
                    && other.deferrability() == key.deferrability()
            }) {
                self.record_declared_constraint(&Constraint::foreign(key))?;
            }
        }
        Ok(())
    }
    pub(crate) fn partition_trigger_conflict(
        &self,
        name: &FullName,
        context: &impl ParseContext,
    ) -> bool {
        if context
            .trigger(&TriggerIdentity::on_table(self.id(), name))
            .is_some()
        {
            return true;
        }
        self.partition_ids(context)
            .any(|child| child.trigger_conflict(name, context))
    }
    fn direct_partitions<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> impl Iterator<Item = &'a CatalogTable> {
        context
            .partition_children(&DependencyIdentity::table(self.id()))
            .iter()
            .filter_map(|id| {
                let DependencyIdentity::Table(id) = id else {
                    return None;
                };
                Some(context.get_table_by_id(*id)?.1)
            })
    }
    fn partition_ids<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> impl Iterator<Item = PartitionChild> + 'a {
        context
            .partition_children(&DependencyIdentity::Table(self.id()))
            .iter()
            .filter_map(PartitionChild::from_dependency)
    }
    pub(crate) fn has_default_partition(&self, context: &impl ParseContext) -> bool {
        self.partition_ids(context).any(|child| match child {
            PartitionChild::Table(id) => context.get_table_by_id(id).is_some_and(|(_, table)| {
                matches!(table.partition_bound(), Some(TablePartitionBound::Default))
            }),
            PartitionChild::ForeignTable(id) => {
                context.foreign_table_by_id(id).is_some_and(|table| {
                    matches!(table.partition_bound(), Some(TablePartitionBound::Default))
                })
            }
        })
    }
    pub(crate) fn rebind_partition_expression(
        &self,
        expr: &mut SemScalarExpr,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let scope =
            ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), self.name());
        expr.walk(&mut ChildRow {
            scope: &scope,
            context,
        })
    }
    fn partition_ancestors<'a>(
        &'a self,
        context: &'a impl ParseContext,
    ) -> impl Iterator<Item = &'a CatalogTable> {
        let mut parent = self.partition_parent();
        std::iter::from_fn(move || {
            let DependencyIdentity::Table(id) = parent? else {
                return None;
            };
            let table = context.get_table_by_id(*id)?.1;
            parent = table.partition_parent();
            Some(table)
        })
    }

    pub(crate) fn inheritable_not_null(
        &self,
        name: &ColumnName,
    ) -> Option<ColumnNullabilityConstraint> {
        let column = self.get_column_def(name)?;
        let explicit = self.constraints.values().find_map(|c| match c {
            Constraint::NotNull(n, true) if n.column_name() == name => Some(n),
            _ => None,
        });
        let declared = match explicit {
            Some(n) => Some(n),
            None => column
                .constraints()
                .iter()
                .filter_map(ColumnConstraint::as_nullability)
                .find(|n| n.is_not_null()),
        };
        if let Some(n) = declared {
            if n.no_inherit() {
                return None;
            }
            return Some(n.clone());
        }
        if column.is_not_null() == Some(true) {
            return Some(ColumnNullabilityConstraint::new(
                self.name(),
                name,
                true,
                None,
                None,
            ));
        }
        None
    }

    /// Column metadata including the current partition ancestors' NOT NULL constraints.
    pub fn effective_columns<'a>(
        &'a self,
        context: &impl ParseContext,
    ) -> Cow<'a, ColumnCollection> {
        let mut columns = Cow::Borrowed(self.declared_columns());
        for parent in self.partition_ancestors(context) {
            for (name, _) in parent.declared_columns().named_columns() {
                if parent
                    .inheritable_not_null(name)
                    .is_some_and(|n| n.is_validated())
                    && let Some(column) = columns.to_mut().get_column_mut(name)
                {
                    column.set_not_null(Some(true));
                }
            }
        }
        columns
    }

    /// Local constraints and inherited declarations bound to this table.
    /// Incompatible same-name checks remain visible as rejected constraints.
    pub fn effective_constraints(
        &self,
        context: &impl ParseContext,
    ) -> Result<Vec<Constraint>, AnalysisError> {
        let mut result = self
            .catalog_constraints()
            .into_iter()
            .map(|(_, c)| c.clone())
            .collect::<Vec<_>>();
        if !self.is_partition() {
            return Ok(result);
        }
        let mut row = PartitionRow::new(self);
        let local = inline_checks(self.declared_columns())
            .map(|c| row.bind(c))
            .collect::<Result<Vec<_>, _>>()?;
        for parent in self.partition_ancestors(context) {
            for (name, _) in parent.declared_columns().named_columns() {
                if self.inheritable_not_null(name).is_none()
                    && !result.iter().any(
                        |c| matches!(c, Constraint::NotNull(n, true) if n.column_name() == name),
                    )
                    && let Some(n) = parent.inheritable_not_null(name)
                {
                    result.push(Constraint::NotNull(n.for_partition(self.name()), true));
                }
            }
            for check in parent
                .checks()
                .cloned()
                .chain(inline_checks(parent.declared_columns()))
                .filter(|c| !c.no_inherit())
            {
                row.merge_check(check, &local, &mut result)?;
            }
        }
        result.sort_by(|a, b| a.name().cmp(b.name()));
        Ok(result)
    }

    pub(crate) fn partition_check_conflict(
        &self,
        context: &impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        if self.is_partition() {
            for constraint in self.effective_constraints(context)? {
                if let Constraint::Check(check) = constraint
                    && !check.can_apply()
                {
                    return Ok(Some(format!(
                        "incompatible partition CHECK {}",
                        check.name()
                    )));
                }
            }
        }
        for child in self.direct_partitions(context) {
            if let Some(message) = child.partition_check_conflict(context)? {
                return Ok(Some(message));
            }
        }
        Ok(None)
    }

    // PostgreSQL before 19 leaves a local CHECK after concurrent detach.
    // Preserve semantic operands without evaluating the boundary expressions.
    pub(crate) fn retain_detach_check(
        &mut self,
        parent: &Self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let scope =
            ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), self.name());
        let Some((table, _)) = context.get_table_by_id(self.id()) else {
            return Ok(());
        };
        let table = table.clone();
        if let Some(check) = parent.detach_check(
            self.partition_bound(),
            &scope,
            Some(self.id()),
            &table,
            context,
            |name| self.has_stored_constraint_name(name),
        )? {
            self.record_declared_constraint(&Constraint::Check(check))?;
        }
        Ok(())
    }
    fn detach_check(
        &self,
        bound: Option<TablePartitionBound<'_>>,
        scope: &ScalarAnalysisContext<'_>,
        id: Option<TableId>,
        table: &FullName,
        context: &mut impl ParseContext,
        occupied: impl Fn(&str) -> bool,
    ) -> Result<Option<CheckConstraint>, AnalysisError> {
        if context.postgres_version().is_none_or(|v| v.major() >= 19) {
            return Ok(None);
        }
        let mut keys = self.partition_keys().cloned().collect::<Vec<_>>();
        for key in &mut keys {
            key.walk(&mut ChildRow { scope, context })?;
        }
        let Some(key) = keys.first() else {
            return Ok(None);
        };
        let predicate = match bound {
            Some(TablePartitionBound::List(values)) => {
                let mut terms = Vec::new();
                for value in values {
                    let equality =
                        DistinctExpr::resolve(context, key.clone(), value.clone(), true)?;
                    terms.push(SemScalarExpr::distinct(equality));
                }
                SemScalarExpr::logical_or(&terms)
            }
            Some(TablePartitionBound::Range(lower, upper)) => {
                let mut terms = keys
                    .iter()
                    .map(|key| SemScalarExpr::null_test(key, true))
                    .collect::<Vec<_>>();
                for (tuple, is_lower) in [(&lower, true), (&upper, false)] {
                    if let Some(predicate) =
                        RangeComponent::endpoint(&keys, tuple, is_lower, context)?
                    {
                        terms.push(predicate);
                    }
                }
                SemScalarExpr::logical_and(&terms)
            }
            _ => return Ok(None),
        };
        let name = if let [SemScalarExpr::ColumnRef(column)] = keys.as_slice() {
            Self::available_column_constraint_name(
                context,
                table,
                column.get_column_name(),
                "check",
                occupied,
            )
        } else {
            format!("{}_check", table.local_name())
        };
        CheckConstraint::analyze(context, id, &name, &predicate).map(Some)
    }
    pub(crate) fn materialize_partition_constraints(
        &mut self,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        for constraint in self.effective_constraints(context)? {
            match &constraint {
                Constraint::Check(check)
                    if !self.checks().any(|local| local.same_inherited_check(check)) =>
                {
                    self.record_declared_constraint(&constraint)?
                }
                Constraint::NotNull(n, true)
                    if self.inheritable_not_null(n.column_name()).is_none() =>
                {
                    self.apply_not_null_constraint(&constraint);
                    self.record_declared_constraint(&constraint)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
    /// Direct partition parent, excluding ordinary inheritance.
    pub fn partition_parent(&self) -> Option<&DependencyIdentity> {
        self.parents().first().filter(|_| self.partition)
    }
    pub(crate) fn apply_partition(&mut self, change: &PartitionChange) {
        let relation = self.relation.get_or_insert_default();
        self.partition = change.attach();
        relation.parents.clear();
        if self.partition {
            relation.parents.push(DependencyIdentity::Table(
                change.parent.expect("validated parent"),
            ));
        }
        relation.bound.clone_from(&change.relation.bound);
        relation.values.clone_from(&change.relation.values);
    }
}
#[cfg(test)]
mod partition_changes {
    use crate::{
        context::{ParseContext, TableInfoRead},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };
    #[test]
    fn partition_checks_follow_ancestry_until_detach() -> testresult::TestResult {
        let mut context = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE TABLE c PARTITION OF p FOR VALUES IN (1)",
            "ALTER TABLE p ADD CONSTRAINT positive CHECK (i IS NOT NULL)",
        ])?;
        let c = test_helpers::name("c");
        let child = context.get_table_impl(&c).unwrap();
        assert!(child.checks().next().is_none());
        use crate::sem::{Constraint, SemScalarExpr};
        let constraints = child.effective_constraints(&context)?;
        let [Constraint::Check(check)] = constraints.as_slice() else {
            panic!("one inherited check")
        };
        assert_eq!(check.table_id(), Some(child.id()));
        let SemScalarExpr::NullTest(test) = check.expression() else {
            panic!("null test")
        };
        assert_eq!(
            test.argument().table_column_reference().unwrap().table_id(),
            child.id()
        );
        context = apply_ownership_sql(context, "ALTER TABLE p DETACH PARTITION c")?.into_context();
        let child = context.get_table_impl(&c).unwrap();
        assert_eq!(child.checks().next().unwrap().table_id(), Some(child.id()));
        Ok(())
    }
    #[test]
    fn partition_nullability_tracks_parent_changes() -> testresult::TestResult {
        use crate::{names::ColumnName, sem::Constraint};
        let mut context = test_helpers::schema(&[
            "CREATE TABLE p(i integer NOT NULL) PARTITION BY LIST(i)",
            "CREATE TABLE c PARTITION OF p FOR VALUES IN (1) PARTITION BY LIST(i)",
            "CREATE TABLE d PARTITION OF c FOR VALUES IN (1)",
        ])?;
        let d = test_helpers::name("d");
        let i = ColumnName::from("i");
        for (sql, required) in [
            ("ALTER TABLE p ALTER i DROP NOT NULL", false),
            ("ALTER TABLE p ALTER i SET NOT NULL", true),
            ("ALTER TABLE p DETACH PARTITION c", true),
            ("ALTER TABLE p ALTER i DROP NOT NULL", true),
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
            assert!(
                context.problems().is_empty(),
                "{sql}: {:?}",
                context.problems()
            );
            let leaf = context.get_table_impl(&d).unwrap();
            assert_eq!(
                leaf.effective_columns(&context)
                    .get_column_def(&i)
                    .unwrap()
                    .is_not_null()
                    == Some(true),
                required,
                "{sql}"
            );
            assert_eq!(
                leaf.effective_constraints(&context)?
                    .iter()
                    .any(|c| matches!(c, Constraint::NotNull(..))),
                required
            );
        }
        Ok(())
    }
    #[test]
    fn partition_check_conflict_rejects_parent_change() -> testresult::TestResult {
        let context = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE TABLE c(i integer,CONSTRAINT positive CHECK (i IS NOT NULL))",
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES IN (1)",
        ])?;
        let context = apply_ownership_sql(
            context,
            "ALTER TABLE p ADD CONSTRAINT positive CHECK (i IS NULL)",
        )?
        .into_context();
        assert!(!context.problems().is_empty());
        assert!(
            context
                .get_table_impl(&test_helpers::name("p"))
                .unwrap()
                .checks()
                .next()
                .is_none()
        );
        Ok(())
    }
    #[test]
    fn partition_changes_survive_layers() -> testresult::TestResult {
        use crate::context::{IndexInfoRead, dependency::DependencyIdentity};
        let frozen = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE INDEX pi ON p(i)",
            "CREATE TABLE c(i integer)",
            "CREATE INDEX ci ON c(i)",
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES IN (NULL)",
        ])?
        .freeze();
        let p = test_helpers::name("p");
        let c = test_helpers::name("c");
        let parent = DependencyIdentity::Table(frozen.get_table_impl(&p).unwrap().id());
        let child = frozen.get_table_impl(&c).unwrap();
        assert_eq!(child.partition_parent(), Some(&parent));
        assert_eq!(child.partition_bound_expressions().count(), 1);
        assert!(frozen.inheritance_children(&parent).is_empty());
        let index = frozen.get_index_impl(&test_helpers::name("ci")).unwrap();
        assert_eq!(
            index.partition_parent(),
            Some(
                &frozen
                    .get_index_impl(&test_helpers::name("pi"))
                    .unwrap()
                    .id()
            )
        );
        let mut context = test_helpers::child(&frozen);
        for sql in [
            "ALTER TABLE p DETACH PARTITION c CONCURRENTLY",
            "ALTER TABLE p DETACH PARTITION c FINALIZE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        assert_eq!(
            context.get_table_impl(&p).unwrap().alter_statements().len(),
            3
        );
        assert!(context.partition_children(&parent).is_empty());
        assert_eq!(frozen.partition_children(&parent).len(), 1);
        let detached = context.get_table_impl(&c).unwrap();
        assert_eq!(child.id(), detached.id());
        assert!(!detached.is_partition());
        assert!(detached.partition_bound().is_none());
        assert!(
            context
                .get_index_by_id(index.id())
                .unwrap()
                .partition_parent()
                .is_none()
        );
        Ok(())
    }
}

/// A resolved or rejected INHERIT or NO INHERIT request.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct InheritanceChange {
    requested: FullName,
    parent: Option<DependencyIdentity>,
    attach: bool,
    applicable: bool,
}

/// A typed-table association request. NOT OF has no requested type.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct TypedTableChange {
    requested: Option<TypeReference>,
    bound: Option<TypeReference>,
    applicable: bool,
}

impl CreateTable {
    pub(crate) fn record_foreign_alter(&mut self, source: &SourcePathWithSpan) {
        source.append_distinct(&mut self.relation.get_or_insert_default().foreign_alter_sources);
    }

    pub(crate) fn foreign_alter_sources(&self) -> &[SourcePathWithSpan] {
        self.relation
            .as_ref()
            .map_or(&[], |relation| relation.foreign_alter_sources.as_slice())
    }

    pub(crate) fn origins(&self) -> Option<&InheritedDeclarations> {
        Some(&self.relation.as_ref()?.inherited)
    }
    pub(crate) fn set_origins(&mut self, origins: &InheritedDeclarations) {
        self.relation
            .get_or_insert_default()
            .inherited
            .clone_from(origins);
    }
    pub(super) fn change_parent(&mut self, change: &InheritanceChange) {
        let parent = change.parent.as_ref().expect("validated parent");
        let parents = &mut self.relation.get_or_insert_default().parents;
        if change.attach {
            parents.push(parent.clone());
        } else {
            parents.retain(|id| id != parent);
        }
    }

    pub(super) fn change_of_type(&mut self, change: &TypedTableChange) {
        self.relation.get_or_insert_default().of_type = change.bound.clone();
    }
}

impl AlterObjSubCommand {
    pub(crate) fn association(
        table: Option<&CatalogTable>,
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<(Self, Option<String>), AnalysisError> {
        if let AlterDefinition::Partition(spec) = command.definition() {
            let requested = FullName::from_ast_name(spec.relation())?;
            let child = match InheritanceChange::resolve(&requested, context) {
                Some(id) => PartitionChild::from_dependency(&id),
                None => None,
            };
            let mut change = PartitionChange {
                requested,
                parent: table.map(CatalogTable::id),
                child,
                concurrent: *spec.concurrent(),
                finalize: matches!(command.operation(), AlterOperation::DetachPartitionFinalize),
                relation: Relation {
                    bound: spec.bound().clone(),
                    ..Relation::default()
                },
                applicable: false,
                indexes: PartitionIndexPlan::default(),
            };
            let failure = match (table, child) {
                (Some(parent), Some(child)) => change.validate(parent, child, context)?,
                _ => Some(format!(
                    "could not resolve partition relation {}",
                    change.requested
                )),
            };
            if failure.is_none()
                && let Some(parent) = table
            {
                change.applicable = change.analyze_indexes(parent, context)?;
            }
            return Ok((Self::Partition(Box::new(change)), failure));
        }
        if let AlterDefinition::Relation(name) = command.definition() {
            let requested = FullName::from_ast_name(name)?;
            let attach = matches!(command.operation(), AlterOperation::AddInherit);
            let parent = InheritanceChange::resolve(&requested, context);
            let failure = match (table, &parent) {
                (Some(child), Some(id)) => child.validate_parent(id, attach, context)?,
                _ => Some(format!(
                    "could not resolve inheritance relation {requested}"
                )),
            };
            return Ok((
                Self::Inheritance(Box::new(InheritanceChange {
                    requested,
                    parent,
                    attach,
                    applicable: failure.is_none(),
                })),
                failure,
            ));
        }
        Self::typed_association(table, command, context)
    }

    fn typed_association(
        table: Option<&CatalogTable>,
        command: &PostgresAlterCommand,
        context: &impl ParseContext,
    ) -> Result<(Self, Option<String>), AnalysisError> {
        let requested = match command.definition() {
            AlterDefinition::Type(name) => Some(TypeReference::from_ast(name)?),
            AlterDefinition::None => None,
            _ => return AnalysisError::raise_unexpected_input("typed table association"),
        };
        let bound = match &requested {
            Some(ty) => context.resolve_bound_type(ty),
            None => None,
        };
        let definition = if let Some(ty) = &bound
            && ty.is_array() != Some(true)
            && let Some(ty) = ty.definition_from_catalog(context)
        {
            ty.as_composite()
        } else {
            None
        };
        let failure = match table {
            None => Some("missing typed table"),
            Some(child) if requested.is_none() => {
                if child.of_type().is_none() {
                    Some("table is not a typed table")
                } else {
                    None
                }
            }
            Some(child) if !child.parents().is_empty() => Some("typed tables cannot inherit"),
            Some(child) => match definition {
                Some(def)
                    if def
                        .name()
                        .is_none_or(|name| context.foreign_table(name).is_none()) =>
                {
                    let mut columns = child.declared_columns().named_columns();
                    let matches = def.fields().all(|field| {
                        columns.next().is_some_and(|(name, column)| {
                            name.as_str() == field.name()
                                && same_attribute(
                                    column,
                                    field.get_type().as_ref(),
                                    field.requested_type(),
                                    field.declaration_collation(),
                                    context,
                                )
                        })
                    });
                    if matches && columns.next().is_none() {
                        None
                    } else {
                        Some("table does not match composite type")
                    }
                }
                _ => Some("OF requires a composite type"),
            },
        };
        Ok((
            Self::TypedTable(Box::new(TypedTableChange {
                requested,
                bound,
                applicable: failure.is_none(),
            })),
            failure.map(str::to_owned),
        ))
    }
}

impl CreateTable {
    pub(crate) fn validate_parent(
        &self,
        id: &DependencyIdentity,
        attach: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        if self.is_partition() || self.is_partitioned() || self.of_type().is_some() {
            return Ok(Some("table cannot participate in inheritance".into()));
        }
        if self.parents().contains(id) == attach {
            return Ok(Some(
                if attach {
                    "duplicate inheritance parent"
                } else {
                    "relation is not a parent"
                }
                .into(),
            ));
        }
        if !attach {
            return Ok(None);
        }
        if let Some((name, _)) = context.get_table_by_id(self.id()) {
            for trigger_name in self.triggers().names() {
                let identity = TriggerIdentity::postgres(name, trigger_name);
                if let Some(trigger) = context.trigger(&identity)
                    && trigger.granularity() == TriggerGranularity::Row
                    && !trigger.transitions().is_empty()
                {
                    return Ok(Some(format!(
                        "row trigger {trigger_name} with transition tables prevents inheritance"
                    )));
                }
            }
        }
        if InheritanceRow::would_cycle(DependencyIdentity::table(self.id()), id, context) {
            return Ok(Some("circular inheritance not allowed".into()));
        }
        self.validate_parent_row(id, false, context)
    }

    fn validate_parent_row(
        &self,
        id: &DependencyIdentity,
        partition: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        InheritanceRow {
            name: self.name().clone(),
            columns: self.declared_columns(),
            temporary: self.temporary(),
            id: Some(self.id()),
            checks: self.checks().collect(),
        }
        .validate(id, partition, None, context)
        .map(|problem| problem.map(|p| p.to_string()))
    }
}

struct InheritanceRow<'a> {
    name: TableName,
    columns: &'a ColumnCollection,
    temporary: bool,
    id: Option<TableId>,
    checks: Vec<&'a CheckConstraint>,
}

/// Failure while comparing a proposed parent with the child row.
#[derive(Clone, Debug, thiserror::Error)]
pub enum InheritanceProblem {
    /// Circular inheritance not allowed.
    #[error("circular inheritance not allowed")]
    Cycle,
    /// Invalid inheritance parent.
    #[error("invalid inheritance parent")]
    Parent,
    /// Missing inherited column.
    #[error("missing inherited column {0}")]
    Missing(ColumnName),
    /// Incompatible inherited column.
    #[error("incompatible inherited column {0}")]
    Incompatible(ColumnName),
    /// Column must be marked not null.
    #[error("column {0} must be marked NOT NULL")]
    Required(ColumnName),
    /// Incompatible generated column.
    #[error("incompatible generated column {0}")]
    Generated(ColumnName),
    /// Conflicting generation expression.
    #[error("conflicting generation expression")]
    Expression,
    /// Missing or incompatible inherited constraint.
    #[error("missing or incompatible inherited constraint {0}")]
    Constraint(String),
}
impl InheritanceProblem {
    const fn cycle() -> Self {
        Self::Cycle
    }
    const fn parent() -> Self {
        Self::Parent
    }
    fn missing(name: &ColumnName) -> Self {
        Self::Missing(name.clone())
    }
    fn incompatible(name: &ColumnName) -> Self {
        Self::Incompatible(name.clone())
    }
    fn required(name: &ColumnName) -> Self {
        Self::Required(name.clone())
    }
    fn generated(name: &ColumnName) -> Self {
        Self::Generated(name.clone())
    }
    const fn expression() -> Self {
        Self::Expression
    }
    fn constraint(name: &str) -> Self {
        Self::Constraint(name.to_owned())
    }
}
/// Compare legacy generation expressions only after all column attributes match.
#[derive(Default)]
struct InheritedGenerations<'a> {
    pairs: Vec<(SemScalarExpr, &'a SemScalarExpr)>,
}

impl<'a> InheritedGenerations<'a> {
    fn compare_columns(
        &mut self,
        columns: &ColumnCollection,
        children: &'a ColumnCollection,
        context: &impl ParseContext,
    ) -> Result<(), InheritanceProblem> {
        let legacy_generation = context.postgres_version().is_some_and(|v| v.major() < 16);

        for (name, parent) in columns.named_columns() {
            let Some(child) = children.get_column_def(name) else {
                return Err(InheritanceProblem::missing(name));
            };
            if !same_attribute(
                child,
                parent.get_type(),
                parent.requested_type(),
                parent.declaration_collation(),
                context,
            ) {
                return Err(InheritanceProblem::incompatible(name));
            }
            if parent.has_inheritable_not_null() && !child.has_inheritable_not_null() {
                return Err(InheritanceProblem::required(name));
            }
            match (parent.generated_constraint(), child.generated_constraint()) {
                (Some(a), Some(b)) if legacy_generation => {
                    self.pairs.push((a.expression().clone(), b.expression()))
                }
                (Some(_), Some(_))
                    if parent.has_virtual_generation() == child.has_virtual_generation() => {}
                (None, None) => (),
                (None, Some(_)) if legacy_generation => (),
                _ => return Err(InheritanceProblem::generated(name)),
            }
        }
        Ok(())
    }

    fn matches_child(self, row: &mut impl SemanticVisitorMut) -> Result<bool, AnalysisError> {
        for (mut expression, child) in self.pairs {
            expression.walk(row)?;
            if &expression != child {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl InheritanceRow<'_> {
    pub(crate) fn validate(
        &self,
        id: &DependencyIdentity,
        partition: bool,
        foreign_partition: Option<&ForeignTableDefinition>,
        context: &mut impl ParseContext,
    ) -> Result<Option<InheritanceProblem>, AnalysisError> {
        let (columns, mut checks): (_, Vec<_>) = match id {
            DependencyIdentity::Table(parent) => {
                let (_, table) = context
                    .get_table_by_id(*parent)
                    .ok_or_else(|| AnalysisError::unexpected_input_error("resolved parent"))?;
                if !partition
                    && (table.is_partition()
                        || table.is_partitioned()
                        || table.temporary() && !self.temporary)
                {
                    return Ok(Some(InheritanceProblem::parent()));
                }
                (
                    table.effective_columns(context),
                    table
                        .effective_constraints(context)?
                        .into_iter()
                        .filter_map(|c| {
                            if let Constraint::Check(check) = c {
                                Some(check)
                            } else {
                                None
                            }
                        })
                        .collect(),
                )
            }
            DependencyIdentity::ForeignTable(parent) => {
                let table = context.foreign_table_by_id(*parent).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("resolved foreign parent")
                })?;
                (Cow::Borrowed(table.columns()), table.checks().to_vec())
            }
            _ => return AnalysisError::raise_unexpected_input("inheritance parent"),
        };
        checks.extend(inline_checks(&columns));
        let mut generations = InheritedGenerations::default();
        if let Err(problem) = generations.compare_columns(&columns, self.columns, context) {
            return Ok(Some(problem));
        }
        if let Some(table) = foreign_partition {
            return self.validate_expressions(
                generations,
                checks,
                &mut table.destination_row(None),
            );
        }
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            &self.name,
            self.id,
        );
        let mut row = ChildRow {
            scope: &scope,
            context,
        };
        self.validate_expressions(generations, checks, &mut row)
    }

    fn validate_expressions(
        &self,
        generations: InheritedGenerations<'_>,
        checks: Vec<CheckConstraint>,
        row: &mut impl SemanticVisitorMut,
    ) -> Result<Option<InheritanceProblem>, AnalysisError> {
        if !generations.matches_child(row)? {
            return Ok(Some(InheritanceProblem::expression()));
        }
        let inline: Vec<_> = inline_checks(self.columns).collect();
        for mut check in checks.into_iter().filter(|c| !c.no_inherit()) {
            if let Some(id) = self.id {
                check.bind_child(id);
            } else {
                check.bind_foreign_row();
            }
            check.walk(row)?;
            if !self.checks.iter().copied().chain(&inline).any(|c| {
                !c.no_inherit()
                    && (!check.validated() || c.validated())
                    && c.same_inherited_check(&check)
            }) {
                return Ok(Some(InheritanceProblem::constraint(check.name())));
            }
        }
        Ok(None)
    }

    fn would_cycle(
        child: DependencyIdentity,
        parent: &DependencyIdentity,
        context: &impl ParseContext,
    ) -> bool {
        let mut pending = vec![parent.clone()];
        let mut visited = HashSet::new();
        while let Some(id) = pending.pop() {
            if id == child {
                return true;
            }
            if !visited.insert(id.clone()) {
                continue;
            }
            let parents = match id {
                DependencyIdentity::Table(id) => {
                    context.get_table_by_id(id).map(|(_, t)| t.parents())
                }
                DependencyIdentity::ForeignTable(id) => {
                    context.foreign_table_by_id(id).map(|t| t.parents())
                }
                _ => None,
            };
            pending.extend_from_slice(parents.unwrap_or_default());
        }
        false
    }
}

fn same_attribute(
    column: &ColumnDefinition,
    ty: Option<&TypeReference>,
    declaration: Option<&WithTypmod<TypeReference>>,
    collation: &DeclarationCollation,
    context: &impl ParseContext,
) -> bool {
    fn modifier(declaration: Option<&WithTypmod<TypeReference>>) -> Option<i32> {
        declaration?.typmod()
    }
    let Some((actual, expected)) = column.get_type().zip(ty) else {
        return false;
    };
    actual.same_catalog_type(expected, context)
        && modifier(column.requested_type()) == modifier(declaration)
        && column
            .declaration_collation()
            .matches_effective(collation, actual, context)
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, TableInfoRead},
        names::FullName,
        sem::{RangeComponent, TablePartitionBound},
        test_helpers,
        test_helpers::{apply_ownership_sql, ownership_context},
    };
    #[test]
    fn inheritance_links_follow_identity_across_catalog_layers() -> testresult::TestResult {
        use crate::context::dependency::DependencyIdentity;
        let frozen = test_helpers::schema(&[
            "CREATE TABLE p(i integer CONSTRAINT positive CHECK (i IS NOT NULL))",
            "CREATE TABLE c(i integer CONSTRAINT positive CHECK (i IS NOT NULL))",
            "ALTER TABLE c INHERIT p",
        ])?
        .freeze();
        let p = test_helpers::name("p");
        let c = test_helpers::name("c");
        let parent = DependencyIdentity::Table(frozen.get_table_impl(&p).unwrap().id());
        let child = DependencyIdentity::Table(frozen.get_table_impl(&c).unwrap().id());
        let mut context = test_helpers::child(&frozen);
        for sql in [
            "ALTER TABLE p RENAME TO renamed",
            "ALTER TABLE renamed INHERIT c",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(!context.problems().is_empty());
        assert!(context.inheritance_children(&child).is_empty());
        assert_eq!(
            context.inheritance_children(&parent),
            std::slice::from_ref(&child)
        );
        let context = apply_ownership_sql(context, "DROP TABLE c")?.into_context();
        assert!(context.inheritance_children(&parent).is_empty());
        assert_eq!(frozen.inheritance_children(&parent), [child]);
        Ok(())
    }

    #[test]
    fn inherited_check_uses_child_identity_in_derived_catalog() -> testresult::TestResult {
        let frozen = test_helpers::schema(&[
            "CREATE TABLESPACE data LOCATION '/catalog-fixture'",
            "CREATE TABLE p(i integer CHECK (i IS NOT NULL), CHECK (i IS NULL) NO INHERIT)",
        ])?
        .freeze();
        let pair = apply_ownership_sql(
            test_helpers::child(&frozen),
            "CREATE UNLOGGED TABLE c() INHERITS(p) WITH (fillfactor=80) TABLESPACE data",
        )?;
        let name = test_helpers::name("c");
        let child = pair.context().get_table_impl(&name).expect("child");
        assert!(child.is_unlogged());
        assert_eq!(child.tablespace(), Some("data"));
        assert_eq!(child.storage_parameters()[0].value(), Some("80"));
        assert_eq!(
            child
                .checks()
                .map(|check| check.table_id())
                .collect::<Vec<_>>(),
            [Some(child.id())]
        );
        assert!(frozen.get_table_impl(&name).is_none());
        Ok(())
    }

    #[test]
    fn partition_access_method_follows_catalog_version() -> testresult::TestResult {
        use crate::{
            ast::StatementNode,
            sem::create_table::relation::Relation,
            test_helpers::{TestParseContext, ownership_statement},
        };
        let StatementNode::Table(ast) =
            ownership_statement("CREATE TABLE p(i integer) PARTITION BY LIST(i) USING heap")?
        else {
            panic!("table")
        };
        for (version, valid) in [
            ("15", false),
            ("16", false),
            ("17", true),
            ("18", true),
            ("19", true),
        ] {
            let context = TestParseContext::default().with_postgres_version(version);
            let mut relation = Relation::default();
            relation.resolve_options(&ast, &context)?;
            assert_eq!(relation.valid(), valid, "{version}");
        }
        Ok(())
    }

    #[test]
    fn partition_rejection_is_atomic() -> testresult::TestResult {
        use crate::test_helpers;
        let mut context = test_helpers::postgres("CREATE TABLE p(i integer) PARTITION BY LIST(i)")?;
        for sql in [
            "CREATE TABLE bad(i integer,g integer GENERATED ALWAYS AS (i) STORED) PARTITION BY LIST(g)",
            "CREATE TABLE bad(i integer,g integer GENERATED ALWAYS AS (i) STORED) PARTITION BY RANGE((g::integer))",
            "CREATE TABLE bad PARTITION OF p FOR VALUES IN ($1::integer)",
        ] {
            let pair = apply_ownership_sql(context, sql)?;
            assert!(
                !pair
                    .ast()
                    .as_create_table()
                    .unwrap()
                    .declarations_can_apply(),
                "{sql}"
            );
            context = pair.into_context();
            assert!(
                context.get_table_impl(&test_helpers::name("bad")).is_none(),
                "{sql}"
            );
        }
        Ok(())
    }

    #[test]
    fn partition_metadata_and_rejection() -> testresult::TestResult {
        let parent = apply_ownership_sql(
            ownership_context(),
            "CREATE TABLE p(i integer NOT NULL) PARTITION BY RANGE(i)",
        )?
        .into_context();
        let pair = apply_ownership_sql(
            parent,
            "CREATE TABLE c PARTITION OF p FOR VALUES FROM (1::integer) TO (MAXVALUE)",
        )?;
        let child = pair
            .context()
            .get_table_impl(&FullName::with_schema("public", "c"))
            .expect("partition");
        let Some(TablePartitionBound::Range(lower, upper)) = child.partition_bound() else {
            panic!("expected range bound")
        };
        assert!(matches!(lower.as_slice(), [RangeComponent::Expression(_)]));
        assert!(matches!(upper.as_slice(), [RangeComponent::MaxValue]));
        assert_eq!(child.parents().len(), 1);
        let mut values = child.partition_bound_expressions();
        assert!(values.next().unwrap().get_type().is_some());
        assert_eq!(values.count(), 0);
        let rejected = apply_ownership_sql(
            pair.into_context(),
            "CREATE TABLE bad PARTITION OF p FOR VALUES IN (1)",
        )?;
        assert!(
            rejected
                .context()
                .get_table_impl(&FullName::with_schema("public", "bad"))
                .is_none()
        );
        Ok(())
    }
}

impl InheritanceChange {
    pub(crate) fn resolve(
        requested: &FullName,
        context: &impl ParseContext,
    ) -> Option<DependencyIdentity> {
        if let Some(key) = context.resolve_relation_name(requested) {
            if let Some(parent) = context.get_table_impl(&key) {
                Some(DependencyIdentity::table(parent.id()))
            } else {
                context
                    .foreign_table(&key)
                    .map(|t| DependencyIdentity::foreign_table(t.id()))
            }
        } else {
            None
        }
    }
    pub(crate) fn validate_foreign(
        table: &ForeignTableDefinition,
        parent: &DependencyIdentity,
        partition: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<InheritanceProblem>, AnalysisError> {
        if InheritanceRow::would_cycle(
            DependencyIdentity::foreign_table(table.id()),
            parent,
            context,
        ) {
            return Ok(Some(InheritanceProblem::cycle()));
        }
        InheritanceRow {
            name: TableName::from(table.name().clone()),
            columns: table.columns(),
            temporary: false,
            id: None,
            checks: table.checks().iter().collect(),
        }
        .validate(
            parent,
            partition,
            if partition { Some(table) } else { None },
            context,
        )
    }
}
