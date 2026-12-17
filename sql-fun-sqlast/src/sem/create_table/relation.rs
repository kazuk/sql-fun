//! Resolve relation declarations against the effective row before catalog publication.
use crate::{
    ast::{
        ColumnConstraint as SyntaxConstraint, CommitAction, PartitionBound, PartitionDatum, Table,
    },
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckConstraint, ColumnCollection, ColumnConstraint,
        ColumnDefinition, CommonType, Constraint, CreateTable, IndexStorageParameter,
        ScalarAnalysisContext, SemScalarExpr, TableExpression, TypeReference,
        traversal::SemanticVisitorMut,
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

#[derive(Clone, Debug, Default)]
pub(super) struct Relation {
    parents: Vec<DependencyIdentity>,
    of_type: Option<TypeReference>,
    unlogged: bool,
    on_commit: Option<CommitAction>,
    tablespace: Option<String>,
    options: Vec<IndexStorageParameter>,
    strategy: Option<String>,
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

impl Relation {
    pub(super) const fn valid(&self) -> bool {
        self.failures.is_empty()
    }
    pub(super) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.keys.iter_mut().chain(&mut self.values)
    }
    fn options(ast: &Table) -> Result<Self, AnalysisError> {
        let extras = ast.extras();
        let mut result = Self {
            unlogged: *extras.unlogged(),
            on_commit: *extras.on_commit(),
            tablespace: extras.tablespace().clone(),
            options: IndexStorageParameter::from_ast_list(ast.options())?,
            bound: extras.partition_bound().clone(),
            ..Self::default()
        };
        if !ast.temporary() && !matches!(result.on_commit, None | Some(CommitAction::None)) {
            result
                .failures
                .push("ON COMMIT requires a temporary table".into());
        }
        if ast.is_partitioned() && (ast.access_method().is_some() || !result.options.is_empty()) {
            result.failures.push(
                "partitioned tables cannot specify an access method or storage parameters".into(),
            );
        }
        for (i, option) in result.options.iter().enumerate() {
            if result.options[..i].iter().any(|prior| {
                prior.name() == option.name() && prior.namespace() == option.namespace()
            }) {
                result
                    .failures
                    .push(format!("duplicate storage parameter {}", option.name()));
            }
            if option.name() == "fillfactor"
                && option.namespace().is_none()
                && !option
                    .value()
                    .is_some_and(|v| matches!(v.parse::<u8>(), Ok(10..=100)))
            {
                result
                    .failures
                    .push("fillfactor must be between 10 and 100".into());
            }
        }
        Ok(result)
    }
    fn typed_columns(
        &mut self,
        ast: &Table,
        context: &impl ParseContext,
    ) -> Result<ColumnCollection, AnalysisError> {
        if let Some(ty) = ast.extras().of_type() {
            if !ast.extras().inherits().is_empty() {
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
        strategy: Option<&str>,
        key_types: &[Option<TypeReference>],
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let Some(bound) = &self.bound else {
            return Ok(());
        };
        if *bound.is_default() {
            if strategy == Some("HASH") {
                self.failures
                    .push("HASH partitions cannot use DEFAULT".into());
            }
            return Ok(());
        }
        let mut values = Vec::new();
        match (strategy, bound.strategy().as_str()) {
            (Some("LIST"), "l") => values.extend(bound.list().iter().map(|v| (0, v))),
            (Some("HASH"), "h") => {
                if *bound.modulus() <= 0 || !(0..*bound.modulus()).contains(bound.remainder()) {
                    self.failures
                        .push("invalid hash partition modulus or remainder".into());
                }
            }
            (Some("RANGE"), "r") => {
                for tuple in [bound.lower(), bound.upper()] {
                    if tuple.len() != key_types.len() {
                        self.failures
                            .push("wrong number of partition bound values".into());
                    }
                    let mut marker = None;
                    for (i, d) in tuple.iter().enumerate() {
                        if marker.is_some_and(|m| m != std::mem::discriminant(d)) {
                            self.failures
                                .push("inconsistent MINVALUE or MAXVALUE suffix".into());
                        }
                        match d {
                            PartitionDatum::Value(v) => values.push((i, v)),
                            _ => marker = Some(std::mem::discriminant(d)),
                        }
                    }
                }
            }
            _ => self
                .failures
                .push("partition bound does not match parent strategy".into()),
        }
        for (i, syntax) in values {
            let expr =
                SemScalarExpr::from_ast_in(syntax, context, &ScalarAnalysisContext::default())?;
            if !expr.check_references_resolved() || matches!(expr, SemScalarExpr::Param(_)) {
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

impl CreateTable {
    pub(crate) fn partition_expressions(&self) -> impl Iterator<Item = &TableExpression> {
        self.relation
            .iter()
            .flat_map(|r| r.keys.iter().chain(&r.values))
    }
    /// Parent identities, including foreign parents, in declaration order.
    pub fn parents(&self) -> &[DependencyIdentity] {
        self.relation.as_ref().map_or(&[], |r| &r.parents)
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
    /// Inspect the supplied bound without comparing or folding expression values.
    pub fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        let bound = self.relation.as_ref()?.bound.as_ref()?;
        if *bound.is_default() {
            return Some(TablePartitionBound::Default);
        }
        let mut expressions = self.partition_bound_expressions();
        match bound.strategy().as_str() {
            "l" => Some(TablePartitionBound::List(expressions.collect())),
            "h" => Some(TablePartitionBound::Hash(
                *bound.modulus(),
                *bound.remainder(),
            )),
            "r" => {
                let mut convert = |tuple: &[PartitionDatum]| {
                    tuple
                        .iter()
                        .map(|datum| match datum {
                            PartitionDatum::Min => Some(RangeComponent::MinValue),
                            PartitionDatum::Max => Some(RangeComponent::MaxValue),
                            PartitionDatum::Value(_) => {
                                expressions.next().map(RangeComponent::Expression)
                            }
                        })
                        .collect::<Option<Vec<_>>>()
                };
                Some(TablePartitionBound::Range(
                    convert(bound.lower())?,
                    convert(bound.upper())?,
                ))
            }
            _ => None,
        }
    }
    /// Analyzed bound expressions in LIST order or lower then upper RANGE order.
    pub fn partition_bound_expressions(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.relation
            .iter()
            .flat_map(|r| r.values.iter().map(TableExpression::expression))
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
        self.relation.as_ref()?.strategy.as_deref()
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
        let mut relation = Relation::options(ast)?;
        if ast.is_partition() && extras.inherits().len() != 1 {
            relation
                .failures
                .push("PARTITION OF requires one parent".into());
        }
        if !extras.inherits().is_empty() || extras.of_type().is_some() {
            self.inherit(ast, context, &mut relation)?;
        }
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
            relation.strategy = Some(spec.strategy().clone());
            if spec.strategy() == "LIST" && spec.keys().len() != 1 {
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
                if let Some(name) = key.name()
                    && self
                        .get_column_def(&ColumnName::from(name.as_str()))
                        .is_some_and(ColumnDefinition::has_generation)
                {
                    relation
                        .failures
                        .push(format!("generated column {name} cannot be a partition key"));
                }
                if !expr.check_references_resolved() || expr.get_type().is_none() {
                    relation.failures.push("unresolved partition key".into());
                }
                let mut modifiers = KeyModifiers {
                    collation: None,
                    operator_class: None,
                };
                if !key.collation().is_empty() {
                    let name = FullName::from_ast_name(key.collation())?;
                    modifiers.collation = context.lookup_collation(&name).resolved_name().cloned();
                    if modifiers.collation.is_none() {
                        relation
                            .failures
                            .push(format!("unknown partition collation {name}"));
                    }
                }
                if !key.operator_class().is_empty() {
                    let name = FullName::from_ast_name(key.operator_class())?;
                    let method = if spec.strategy() == "HASH" {
                        "hash"
                    } else {
                        "btree"
                    };
                    modifiers.operator_class = context
                        .lookup_operator_class(&name, method)
                        .resolved_name()
                        .cloned();
                    if modifiers.operator_class.is_none() {
                        relation
                            .failures
                            .push(format!("unknown partition operator class {name}"));
                    }
                }
                relation.modifiers.push(modifiers);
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
        relation: &mut Relation,
    ) -> Result<(), AnalysisError> {
        let mut columns = relation.typed_columns(ast, context)?;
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
        let checks = self.copy_parents(ast, context, relation, &mut columns, &overrides)?;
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
        self.bind_inherited_expressions(ast, context, relation, checks)
    }

    fn copy_parents(
        &mut self,
        ast: &Table,
        context: &mut impl ParseContext,
        relation: &mut Relation,
        columns: &mut ColumnCollection,
        overrides: &[ColumnName],
    ) -> Result<Vec<CheckConstraint>, AnalysisError> {
        let mut checks = Vec::new();
        let mut partition_keys = None;
        if ast.is_partitioned() && !ast.is_partition() && !ast.extras().inherits().is_empty() {
            relation
                .failures
                .push("a partitioned table cannot use INHERITS".into());
        }
        for syntax in ast.extras().inherits() {
            let requested = FullName::from_ast_name(syntax)?;
            let Some(key) = context.resolve_relation_name(&requested) else {
                relation
                    .failures
                    .push(format!("relation {requested} does not exist"));
                continue;
            };
            let (id, source, mut inherited) = if let Some(parent) = context.get_table_impl(&key) {
                if ast.is_partition() != parent.is_partitioned()
                    || (!ast.is_partition() && parent.is_partition())
                {
                    relation
                        .failures
                        .push(format!("invalid inheritance parent {key}"));
                    continue;
                }
                if parent.temporary() && !ast.temporary()
                    || ast.is_partition() && parent.temporary() != ast.temporary()
                {
                    relation
                        .failures
                        .push("incompatible parent persistence".into());
                }
                if ast.is_partition() {
                    self.inherit_partition_constraints(parent)?;
                    let types = parent
                        .partition_keys()
                        .map(SemScalarExpr::get_type)
                        .collect::<Vec<_>>();
                    partition_keys = Some((parent.partition_strategy().map(str::to_owned), types));
                }
                (
                    DependencyIdentity::Table(parent.id()),
                    parent.declared_columns(),
                    parent.checks().cloned().collect::<Vec<_>>(),
                )
            } else if !ast.is_partition()
                && let Some(parent) = context.foreign_table(&key)
            {
                (
                    DependencyIdentity::ForeignTable(parent.id()),
                    parent.columns(),
                    parent.checks().to_vec(),
                )
            } else {
                relation
                    .failures
                    .push(format!("invalid inheritance parent {key}"));
                continue;
            };
            if relation.parents.contains(&id) {
                relation.failures.push(format!("duplicate parent {key}"));
                continue;
            }
            relation.parents.push(id);
            relation
                .failures
                .extend(columns.copy_foreign_columns(source, None, overrides));
            if ast.is_partition() {
                for (name, column) in source.named_columns() {
                    if let Some(identity) = column.identity_constraint()
                        && let Some(child) = columns.get_column_mut(name)
                    {
                        child.push_constraint(ColumnConstraint::Identity(identity.clone()));
                    }
                }
            }
            for (_, column) in source.named_columns() {
                inherited.extend(
                    column
                        .constraints()
                        .iter()
                        .filter_map(|c| c.as_check())
                        .map(CheckConstraint::from_foreign_inline),
                );
            }
            checks.extend(inherited.into_iter().filter(|c| !c.no_inherit()));
        }
        if let Some((strategy, types)) = partition_keys {
            relation.resolve_bounds(strategy.as_deref(), &types, context)?;
        }
        Ok(checks)
    }

    fn inherit_partition_constraints(&mut self, parent: &Self) -> Result<(), AnalysisError> {
        for constraint in parent.constraints.values() {
            if matches!(
                constraint,
                Constraint::PrimaryKey(_) | Constraint::Unique(_) | Constraint::Foreign(_)
            ) {
                let mut child = constraint.clone();
                // PostgreSQL generates a separate index name for the partition.
                child.rename_index_backed_constraint("");
                self.record_declared_constraint(&child)?;
            }
        }
        Ok(())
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
            self.record_declared_constraint(&Constraint::Check(check))?;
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
