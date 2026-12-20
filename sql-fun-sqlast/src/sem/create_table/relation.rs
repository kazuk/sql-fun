//! Resolve relation declarations against the effective row before catalog publication.
use crate::{
    ast::{
        ColumnConstraint as SyntaxConstraint, CommitAction, Expr, IndexExpression, PartitionBound,
        PartitionDatum, Table, TableExtras,
    },
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckConstraint, ColumnCollection, ColumnConstraint,
        ColumnDefinition, CommonType, Constraint, CreateTable, IndexStorageChange,
        IndexStorageParameter, ScalarAnalysisContext, SemScalarExpr, TableExpression,
        TypeReference,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};
use sql_fun_core::analysis_problem::QueryAnalysisStage;
use std::collections::HashSet;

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
enum Strategy {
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
    const fn method(self) -> &'static str {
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

#[derive(Clone, Debug, Default)]
pub(crate) struct Relation {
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
            if result.operator_class.is_none() {
                failures.push(format!("unknown partition operator class {name}"));
            }
        }
        Ok(result)
    }
}

impl Relation {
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
                && let Some(def) = reference.definition_from_catalog(context)
                && def.is_composite_type()
            {
                return Ok(def.get_composite_type_columns());
            }
            self.failures.push("OF requires a composite type".into());
        }
        Ok(ColumnCollection::default())
    }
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

impl InheritedRow {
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
        let Some(Some(strategy)) = parent.relation.as_ref().map(|r| r.strategy) else {
            self.relation
                .failures
                .push(format!("invalid partition parent {key}"));
            return Ok(());
        };
        if parent.temporary() != temporary {
            self.relation
                .failures
                .push("incompatible parent persistence".into());
        }
        self.copy_source(
            DependencyIdentity::Table(parent.id()),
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
                DependencyIdentity::Table(parent.id()),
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
        for (_, column) in source.named_columns() {
            self.checks.extend(
                column
                    .constraints()
                    .iter()
                    .filter_map(|c| c.as_check())
                    .filter(|c| !c.no_inherit())
                    .map(CheckConstraint::from_foreign_inline),
            );
        }
    }

    fn partition_constraints(&mut self, parent: &CreateTable) {
        for (name, column) in parent.declared_columns().named_columns() {
            if let Some(identity) = column.identity_constraint()
                && let Some(child) = self.columns.get_column_mut(name)
            {
                child.push_constraint(ColumnConstraint::identity(identity.clone()));
            }
        }
        for constraint in parent.constraints.values() {
            if matches!(
                constraint,
                Constraint::PrimaryKey(_) | Constraint::Unique(_) | Constraint::Foreign(_)
            ) {
                let mut child = constraint.clone();
                // The child has its own index name.
                child.rename_index_backed_constraint("");
                self.constraints.push(child);
            }
        }
    }
}
impl CreateTable {
    pub(super) fn set_unlogged(&mut self, value: bool) {
        self.relation.get_or_insert_with(Box::default).unlogged = value;
    }

    pub(super) fn set_tablespace(&mut self, name: &str) {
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
    pub(crate) fn partition_modifier_dependencies(&self) -> Vec<DependencyIdentity> {
        let mut targets = Vec::new();
        let Some(relation) = &self.relation else {
            return targets;
        };
        let Some(strategy) = relation.strategy else {
            return targets;
        };
        for (collation, class) in self.partition_key_modifiers() {
            if let Some(name) = collation {
                targets.push(DependencyIdentity::collation(name));
            }
            if let Some(name) = class {
                targets.push(DependencyIdentity::OperatorClass(
                    name.clone(),
                    strategy.method().into(),
                ));
            }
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
            let scope = ScalarAnalysisContext::declared_table(self, &target);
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
        let Some(relation) = &mut self.relation else {
            return Ok(());
        };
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
        let overrides = ast
            .columns()
            .iter()
            .filter(|c| {
                c.constraints()
                    .iter()
                    .any(|c| matches!(c.constraint(), SyntaxConstraint::Default(_)))
            })
            .map(|c| ColumnName::from(c.name().as_str()))
            .collect::<Vec<_>>();
        let InheritedRow {
            mut columns,
            checks,
            constraints,
            mut relation,
        } = InheritedRow::resolve(ast.extras(), ast.temporary(), &overrides, context)?;
        for constraint in constraints {
            self.record_declared_constraint(&constraint)?;
        }
        if ast.is_partition() || ast.extras().of_type().is_some() {
            let mut seen = HashSet::new();
            for syntax in ast.columns() {
                if !seen.insert(syntax.name()) {
                    relation
                        .failures
                        .push(format!("duplicate column {}", syntax.name()));
                    continue;
                }
                let name = ColumnName::from(syntax.name().as_str());
                if let Some(column) = columns.get_column_mut(&name) {
                    if overrides.contains(&name) {
                        column.replace_default(None);
                    }
                    ColumnDefinition::resolve_ast_constraints(
                        syntax, context, &self.name, &name, column,
                    )?;
                } else {
                    relation
                        .failures
                        .push(format!("unknown inherited column {name}"));
                }
            }
        } else {
            columns.merge_foreign_declarations(
                std::mem::take(&mut self.columns),
                &overrides,
                &mut relation.failures,
            );
        }
        self.columns = columns;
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
        let scope = ScalarAnalysisContext::declared_table(self, &target);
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

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, TableInfoRead},
        names::FullName,
        sem::{RangeComponent, TablePartitionBound},
        test_helpers::column_rename,
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
    };
    #[test]
    fn inherited_check_uses_child_identity_in_derived_catalog() -> testresult::TestResult {
        let frozen = column_rename::schema(&[
            "CREATE TABLE p(i integer CHECK (i IS NOT NULL), CHECK (i IS NULL) NO INHERIT)",
        ])?
        .freeze();
        let pair = apply_ownership_sql(
            column_rename::child(&frozen),
            "CREATE UNLOGGED TABLE c() INHERITS(p) WITH (fillfactor=80) TABLESPACE data",
        )?;
        let name = column_rename::name("c");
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
            test_helpers::{TestParseContext, ownership::ownership_statement},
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
        use crate::test_helpers::schema_creation;
        let mut context =
            schema_creation::postgres("CREATE TABLE p(i integer) PARTITION BY LIST(i)")?;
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
                context
                    .get_table_impl(&column_rename::name("bad"))
                    .is_none(),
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
        let data = child.relation.as_ref().unwrap();
        assert_eq!(data.parents.len(), 1);
        assert_eq!(data.bound.as_ref().unwrap().lower().len(), 1);
        assert_eq!(data.values.len(), 1);
        assert!(data.values[0].expression().get_type().is_some());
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
