mod column_def;
mod ddl;
mod generated_sequences;
mod relation;

#[cfg(test)]
pub(crate) use self::relation::InheritedRow;
pub use self::{
    column_def::{ColumnCollation, ColumnDefinition},
    relation::{
        InheritanceChange, InheritanceProblem, PartitionChange, PartitionChild, RangeComponent,
        TablePartitionBound, TypedTableChange,
    },
};
pub(crate) use self::{
    generated_sequences::GeneratedSequences,
    relation::{
        ChildRow, InheritanceRow, InheritanceSource, InheritedDeclarations, PartitionRow, Relation,
        Strategy,
    },
};
use crate::{
    names::ConstraintName,
    sem::{PartitionIndexPlan, TablespaceReference},
};

use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    ast::{CreateTableMode, Dialect},
    catalog_objects::{Table, TablespaceId},
    context::{
        GetSourcePathWithSpan, ParseContext,
        dependency::{DependencyIdentity, DependencyTargets},
    },
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckConstraint, ColumnConstraint, ColumnConstraintTrait,
        ColumnDrop, ColumnRename, Constraint, ConstraintNames, ConstraintTarget, CreateIndex,
        CreateSequence, ForeignKeyColumnConstraint, ForeignKeyConstraint, GeneratedSequenceView,
        IndirectionExpr, Kind, SemScalarExpr, SemanticVisitor, SemanticVisitorMut, SequenceId,
        SourcePathWithSpan, SystemColumnRef, TableConstraintView, TableConstraints,
        TableDeclaration, TableExpression, TableGeneratedSequences, TypeReference,
        problem::CreationProblem,
    },
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

/// Accumulated effective constraints for a partition.
pub(crate) struct PartitionConstraints(Vec<Constraint>);

impl PartitionConstraints {
    pub(crate) const fn new(constraints: Vec<Constraint>) -> Self {
        Self(constraints)
    }

    fn inherit_not_null(&mut self, name: &ColumnName, parent: &Table, child: &Table) {
        if child.inheritable_not_null(name).is_none()
            && !self
                .0
                .iter()
                .any(|c| matches!(c, Constraint::NotNull(n, true) if n.column_name() == name))
            && let Some(n) = parent.inheritable_not_null(name)
        {
            self.0
                .push(Constraint::NotNull(n.for_partition(child.name()), true));
        }
    }

    pub(crate) fn merge_check(
        &mut self,
        row: &mut PartitionRow,
        check: CheckConstraint,
        local: &[CheckConstraint],
    ) -> Result<(), AnalysisError> {
        let mut check = row.bind(check)?;
        for existing in self.0.iter().filter_map(Constraint::as_check).chain(local) {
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
        self.0.push(Constraint::Check(check));
        Ok(())
    }

    pub(crate) fn into_constraints(self) -> Vec<Constraint> {
        self.0
    }

    pub(crate) fn sort(&mut self) {
        self.0.sort_by(|a, b| a.name().cmp(b.name()));
    }

    pub(crate) fn check_conflict(&self) -> Option<String> {
        self.0.iter().find_map(|constraint| {
            let check = constraint.as_check()?;
            if check.can_apply() {
                None
            } else {
                Some(format!("incompatible partition CHECK {}", check.name()))
            }
        })
    }

    pub(crate) fn materialize(self, table: &mut Table) -> Result<(), AnalysisError> {
        for constraint in self.0 {
            match &constraint {
                Constraint::Check(check) if !table.has_matching_inherited_check(check) => {
                    table.record_declared_constraint(&constraint)?;
                }
                Constraint::NotNull(n, true)
                    if table.inheritable_not_null(n.column_name()).is_none() =>
                {
                    table.apply_not_null_constraint(&constraint);
                    table.record_declared_constraint(&constraint)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// columns in table
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColumnCollection(Vec<ColumnDefinition>);

impl ColumnCollection {
    pub(crate) fn inherit_partition_not_null(
        &self,
        parent: &Table,
        child: &Table,
        constraints: &mut PartitionConstraints,
    ) {
        for (name, _) in self.named_columns() {
            constraints.inherit_not_null(name, parent, child);
        }
    }

    pub(super) fn inline_checks(&self) -> impl Iterator<Item = CheckConstraint> {
        self.0.iter().flat_map(ColumnDefinition::inline_checks)
    }

    pub(crate) fn bound_partition_checks(
        &self,
        row: &mut PartitionRow,
    ) -> Result<Vec<CheckConstraint>, AnalysisError> {
        self.inline_checks().map(|check| row.bind(check)).collect()
    }

    pub(crate) fn merge_inherited_checks(
        &self,
        row: &mut PartitionRow,
        local: &[CheckConstraint],
        constraints: &mut PartitionConstraints,
    ) -> Result<(), AnalysisError> {
        for check in self.inline_checks().filter(|check| !check.no_inherit()) {
            constraints.merge_check(row, check, local)?;
        }
        Ok(())
    }

    pub(crate) fn inherit_validated_not_null(&self, parent: &Table, columns: &mut Cow<'_, Self>) {
        for (name, _) in self.named_columns() {
            if parent
                .inheritable_not_null(name)
                .is_some_and(|n| n.is_validated())
                && let Some(column) = columns.to_mut().get_column_mut(name)
            {
                column.set_not_null(Some(true));
            }
        }
    }

    pub(crate) fn dependency_column_names(&self) -> impl Iterator<Item = ColumnName> {
        self.names().into_iter().chain(
            SystemColumnRef::ATTRIBUTES
                .into_iter()
                .map(ColumnName::from),
        )
    }

    pub(crate) fn has_check_name(&self, name: &str) -> bool {
        self.0.iter().any(|column| column.has_check_name(name))
    }

    pub(crate) fn has_columns_absent_from(&self, other: &Self) -> bool {
        self.named_columns()
            .any(|(name, _)| other.get_column_def(name).is_none())
    }

    pub(crate) fn has_non_generated_column_after_drop(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        self.0
            .iter()
            .any(|column| column.survives_as_non_generated(context, change))
    }

    pub(crate) fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for column in &mut self.0 {
            column.rename_column_dependencies(rename, owned)?;
        }
        Ok(())
    }

    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for column in &self.0 {
            column.collect_drop_dependencies(context, change, owner, owned)?;
        }
        Ok(())
    }

    pub(crate) fn remove_named_check(&mut self, name: &str) {
        for column in &mut self.0 {
            column.remove_named_check(name);
        }
    }

    pub(crate) fn reserve_check_names(&self, names: &mut ConstraintNames) {
        for column in &self.0 {
            column.reserve_check_names(names);
        }
    }

    pub(crate) fn index_inline_constraints(
        &self,
        locations: &mut HashMap<ConstraintName, (usize, usize)>,
        slots: &mut HashMap<usize, (usize, usize)>,
    ) {
        locations.clear();
        slots.clear();
        for (i, column) in self.0.iter().enumerate() {
            column.index_inline_constraints(i, locations, slots);
        }
    }

    pub(crate) fn inline_constraint_names(
        &self,
    ) -> impl Iterator<Item = (&str, &ColumnConstraint)> {
        self.0
            .iter()
            .flat_map(ColumnDefinition::inline_constraint_names)
    }

    pub(crate) fn stored_inline_constraint_names(&self) -> impl Iterator<Item = &str> {
        self.inline_constraint_names().map(|(name, _)| name)
    }

    pub(crate) fn new_inline_foreign_keys<'a>(
        &'a self,
        previous: Option<&'a Self>,
        table: TableId,
    ) -> impl Iterator<Item = (DependencyIdentity, &'a ForeignKeyColumnConstraint)> + 'a {
        self.inline_foreign_keys().filter_map(move |key| {
            let identity = key.dependency_identity(table)?;
            if previous.is_some_and(|previous| {
                previous
                    .inline_foreign_keys()
                    .filter_map(|key| key.dependency_identity(table))
                    .any(|old| old == identity)
            }) {
                return None;
            }
            Some((identity, key))
        })
    }

    pub(crate) fn pending_sqlite_inline_foreign_keys(
        &self,
        table: TableId,
    ) -> impl Iterator<Item = (&FullName, DependencyIdentity)> {
        self.inline_foreign_keys().filter_map(move |key| {
            Some((key.pending_sqlite_name()?, key.dependency_identity(table)?))
        })
    }

    pub(crate) fn inline_foreign_key_dependency_identities(
        &self,
        table: TableId,
    ) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.inline_foreign_keys()
            .filter_map(move |key| key.dependency_identity(table))
    }

    pub(crate) fn declared_column_dependency_identities(
        &self,
        table: TableId,
    ) -> impl Iterator<Item = DependencyIdentity> {
        self.names()
            .into_iter()
            .map(move |column| DependencyIdentity::TableColumn(table, column))
    }

    pub(crate) fn inherit_identity_constraints(&mut self, parent: &Self) {
        for (name, column) in parent.named_columns() {
            if let Some(identity) = column.identity_constraint()
                && let Some(child) = self.get_column_mut(name)
            {
                child.push_constraint(ColumnConstraint::identity(identity.clone()));
            }
        }
    }

    pub(crate) fn has_inline_foreign_keys(&self) -> bool {
        self.inline_foreign_keys().next().is_some()
    }

    pub(crate) fn has_named_inline_check(&self, name: &str) -> bool {
        self.named_inline_constraints(name)
            .any(|item| item.as_check().is_some())
    }

    pub(crate) fn has_named_inline_foreign_key(&self, name: &str) -> bool {
        self.inline_foreign_keys()
            .any(|key| key.name() == Some(name))
    }

    pub(crate) fn resolve_constraint_target(
        &self,
        name: &str,
        table: Option<&Constraint>,
        include_not_null: bool,
    ) -> ConstraintTarget {
        let mut inline = self
            .named_inline_constraints(name)
            .filter(|constraint| include_not_null || constraint.as_nullability().is_none());
        ConstraintTarget::from_matches(table, inline.next(), inline.next())
    }

    pub(crate) fn named_inline_constraints<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = &'a ColumnConstraint> {
        self.inline_constraint_names().filter_map(
            move |(key, constraint)| {
                if key == name { Some(constraint) } else { None }
            },
        )
    }

    pub(crate) fn set_primary_key_not_null(&mut self, keys: &[ColumnName]) {
        for key in keys {
            if let Some(column) = self.get_column_mut(key) {
                column.set_not_null(Some(true));
            }
        }
    }

    pub(crate) fn find_inline_foreign_key(
        &self,
        name: Option<&str>,
        slot: Option<usize>,
    ) -> Option<ColumnConstraint> {
        self.0
            .iter()
            .find_map(|column| column.find_inline_foreign_key(name, slot))
            .cloned()
    }

    pub(crate) fn inline_foreign_key_identities(
        &self,
        id: TableId,
    ) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.inline_foreign_keys().filter_map(move |key| {
            if let Some(name) = key.name() {
                Some(DependencyIdentity::Constraint(id, name.into()))
            } else {
                key.catalog_slot()
                    .map(|slot| DependencyIdentity::InlineForeignKey(id, slot))
            }
        })
    }

    pub(crate) fn set_column_default(&mut self, name: &ColumnName, expression: &SemScalarExpr) {
        if let Some(column) = self.get_column_mut(name) {
            column.set_default(expression);
        }
    }

    pub(crate) fn remove_column(&mut self, name: &ColumnName) {
        self.0.retain(|c| c.name().as_ref() != Some(name));
    }
    /// Retained columns in declaration order, including unnamed outputs.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnDefinition> {
        self.0.iter()
    }

    pub(crate) fn inline_foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyColumnConstraint> {
        self.columns()
            .flat_map(ColumnDefinition::constraints)
            .filter_map(ColumnConstraint::as_foreign_key)
    }

    pub(crate) fn constraint_at(&self, column: usize, constraint: usize) -> &ColumnConstraint {
        &self.0[column].constraints()[constraint]
    }

    pub(crate) fn constraint_at_mut(
        &mut self,
        column: usize,
        constraint: usize,
    ) -> &mut ColumnConstraint {
        self.0[column].constraint_mut(constraint)
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for column in &self.0 {
            column.visit_references(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn check_scope_columns(&self) -> Self {
        // Bind CHECK to row fields, not recursively retained column CHECK bodies.
        Self(
            self.0
                .iter()
                .map(|column| {
                    ColumnDefinition::new(
                        column.name(),
                        column.get_type(),
                        column.is_not_null(),
                        &[],
                    )
                })
                .collect(),
        )
    }

    pub(crate) fn with_declared_column(mut self, column: &ColumnDefinition) -> Self {
        if let Some(name) = column.name()
            && let Some(existing) = self.get_column_mut(name)
        {
            *existing = column.clone();
            return self;
        }
        self.0.push(column.clone());
        self
    }

    pub(crate) fn common_function_shape(outputs: &[Self]) -> Option<Self> {
        let first = outputs.first()?;
        if outputs.iter().any(|output| output.names() != first.names()) {
            return None;
        }
        Some(Self(
            first
                .0
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    let ty = column.get_type().filter(|ty| {
                        !ty.is_simple_infer_arg()
                            && !ty.is_common_infer_arg()
                            && outputs
                                .iter()
                                .all(|output| output.0[index].get_type() == Some(*ty))
                    });
                    ColumnDefinition::new(column.name(), ty, column.is_not_null(), &[])
                })
                .collect(),
        ))
    }

    pub(crate) fn refresh_function_output(&mut self, columns: &Self) {
        // Ordinality belongs to the invocation and follows the function's fields.
        let trailing = self.0.get(columns.0.len()..).unwrap_or_default().to_vec();
        *self = columns.clone();
        self.0.extend(trailing);
    }

    pub(crate) fn fmt_type_shape(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "row(")?;
        for (index, column) in self.0.iter().enumerate() {
            if index > 0 {
                write!(f, ", ")?;
            }
            if let Some(ty) = column.get_type() {
                write!(f, "{ty}")?;
            } else {
                write!(f, "?")?;
            }
        }
        write!(f, ")")
    }

    pub(crate) fn inline_primary_key_columns(&self) -> Vec<&ColumnName> {
        self.0
            .iter()
            .filter(|column| column.has_inline_primary_key())
            .filter_map(|column| column.name().as_ref())
            .collect()
    }

    pub(crate) fn project_expression(
        &self,
        base: &SemScalarExpr,
    ) -> Vec<(ColumnName, SemScalarExpr)> {
        self.0
            .iter()
            .map(|field| {
                (
                    field.name().as_ref().expect("composite field name").clone(),
                    IndirectionExpr::projected_member(base, field),
                )
            })
            .collect()
    }

    pub(crate) fn find_column(&self, name: &ColumnName, sqlite: bool) -> Option<&ColumnDefinition> {
        self.0.iter().find(|column| {
            column.name().as_ref().is_some_and(|candidate| {
                if sqlite {
                    candidate.as_str().eq_ignore_ascii_case(name.as_str())
                } else {
                    candidate == name
                }
            })
        })
    }
    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) {
        for column in &mut self.0 {
            column.rename_column_name(rename);
        }
    }

    pub(crate) fn declarations_can_apply(&self) -> bool {
        self.0.iter().all(ColumnDefinition::declaration_can_apply)
    }

    pub(crate) fn rename_expressions(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        for column in &mut self.0 {
            column.rename_expressions(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for column in &mut self.0 {
            column.rename_relation(old, new);
        }
    }

    pub(crate) fn column_at(&self, index: usize) -> Option<&ColumnDefinition> {
        self.0.get(index)
    }

    /// add column
    #[must_use]
    pub const fn new(columns: Vec<ColumnDefinition>) -> Self {
        Self(columns)
    }

    /// Ordered field targets, only when every declaration has a resolved type.
    pub(crate) fn field_types(&self) -> Option<Vec<TypeReference>> {
        self.0
            .iter()
            .map(ColumnDefinition::get_type_cloned)
            .collect()
    }

    pub(crate) fn matches_type_structure_with(
        &self,
        other: &Self,
        matches: impl Fn(&TypeReference, &TypeReference) -> bool,
    ) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|(left, right)| {
                match (left.get_type_cloned(), right.get_type_cloned()) {
                    (Some(left), Some(right)) => matches(&left, &right),
                    _ => false,
                }
            })
    }

    /// Whether the collection contains no columns.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn explicit_postgres_collations(
        &self,
    ) -> impl Iterator<Item = (&ColumnName, &FullName)> {
        self.0.iter().filter_map(|column| {
            Some((
                column.name().as_ref()?,
                column.declaration_collation().lookup()?.resolved_name()?,
            ))
        })
    }

    pub(crate) fn dependency_expressions(
        &self,
        table: TableId,
    ) -> Vec<(DependencyIdentity, &TableExpression)> {
        self.named_columns()
            .flat_map(|(name, column)| column.dependency_expressions(table, name))
            .collect()
    }

    pub(crate) fn prepare_expressions(
        &mut self,
        collect: &mut impl FnMut(&SemScalarExpr) -> Result<DependencyTargets, AnalysisError>,
    ) -> Result<(), AnalysisError> {
        for expression in self.expressions_mut() {
            expression.prepare(&mut *collect)?;
        }
        Ok(())
    }

    pub(crate) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.0
            .iter_mut()
            .flat_map(ColumnDefinition::expressions_mut)
    }

    pub(crate) fn named_columns(&self) -> impl Iterator<Item = (&ColumnName, &ColumnDefinition)> {
        self.0
            .iter()
            .filter_map(|column| Some((column.name().as_ref()?, column)))
    }

    pub(crate) fn named_types(&self) -> impl Iterator<Item = (&ColumnName, &TypeReference)> {
        self.0
            .iter()
            .filter_map(|column| Some((column.name().as_ref()?, column.get_type()?)))
    }

    /// Named columns in declaration order, preserving duplicate names.
    #[must_use]
    pub fn names(&self) -> Vec<ColumnName> {
        self.0
            .iter()
            .filter_map(|column| column.name().clone())
            .collect()
    }
}

#[cfg(test)]
mod column_collection_tests {
    use crate::{
        names::ColumnName,
        sem::create_table::{ColumnCollection, ColumnDefinition},
    };

    #[test]
    fn names_keep_order_and_duplicates_without_unnamed_columns() {
        let b = ColumnName::from("b");
        let a = ColumnName::from("a");
        let columns = ColumnCollection::new(vec![
            ColumnDefinition::new(&Some(b.clone()), None, None, &[]),
            ColumnDefinition::new(&None, None, None, &[]),
            ColumnDefinition::new(&Some(a.clone()), None, None, &[]),
            ColumnDefinition::new(&Some(b.clone()), None, None, &[]),
        ]);
        assert_eq!(columns.names(), vec![b.clone(), a, b]);
        assert!(ColumnCollection::default().names().is_empty());
    }
}

impl ColumnCollection {
    pub(crate) fn scalar_function_output(name: &ColumnName, ty: &TypeReference) -> Self {
        Self(vec![ColumnDefinition::new(
            &Some(name.clone()),
            Some(ty),
            None,
            &[],
        )])
    }

    pub(crate) fn row_type_columns(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|column| {
                    ColumnDefinition::new(
                        column.name(),
                        column.get_type_cloned().as_ref(),
                        None,
                        &[],
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod test_table_row_returns_do_not_inherit_storage_constraints {
    use crate::{
        sem::PgBuiltInType,
        test_helpers::{output_type, table_function_query},
    };

    #[test]
    fn table_row_returns_do_not_inherit_storage_constraints() {
        use crate::{
            context::BaseParseContext,
            names::{ColumnName, FullName, TableName},
        };
        let (query, context) = table_function_query("SELECT r.a FROM row_fun() r", false);
        assert_eq!(
            context.reported_problem_count(),
            0,
            "{:?}",
            context.reported_problems()
        );
        assert_eq!(output_type(&query, "a"), Some(PgBuiltInType::int4()));
        let column = ColumnName::from("a");
        assert_eq!(
            query.get_result_column_def(&column).unwrap().is_not_null(),
            None
        );
        let table = context
            .get_table(&TableName::from(FullName::with_schema(
                "public", "row_item",
            )))
            .unwrap();
        assert_eq!(
            table.get_column_def(&column).unwrap().is_not_null(),
            Some(true)
        );
    }
}

impl ColumnCollection {
    /// find mutateble column by name
    pub fn get_column_mut(&mut self, column_name: &ColumnName) -> Option<&mut ColumnDefinition> {
        self.0
            .iter_mut()
            .find(|c| c.name().as_ref() == Some(column_name))
    }

    /// get column definition by name
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<&ColumnDefinition> {
        self.0
            .iter()
            .find(|c| c.name().as_ref() == Some(column_name))
    }

    /// test column existing
    #[must_use]
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.0.iter().any(|c| c.name().as_ref() == Some(column))
    }

    /// get column definition by index
    #[must_use]
    pub fn get_at(&self, column_index: usize) -> Option<&ColumnDefinition> {
        self.0.get(column_index)
    }

    /// get column definition with skip count
    #[must_use]
    pub fn get_column_def_with_skip_count(
        &self,
        column_name: &ColumnName,
        skip_count: usize,
    ) -> Option<&ColumnDefinition> {
        self.0[skip_count..]
            .iter()
            .find(|c| c.name().as_ref() == Some(column_name))
    }

    pub(crate) fn apply_not_null_constraint(&mut self, constraint: &Constraint) {
        if let Constraint::NotNull(value, true) = constraint
            && value.is_validated()
            && let Some(column) = self.get_column_mut(value.column_name())
        {
            column.set_not_null(Some(true));
        }
    }

    pub(crate) fn apply_inline_primary_key_nullability(&mut self) {
        for column in &mut self.0 {
            column.apply_primary_key_nullability();
        }
    }

    pub(crate) fn copy_foreign_columns(
        &mut self,
        source: &Self,
        options: Option<u32>,
        overrides: &[ColumnName],
    ) -> Option<String> {
        for (name, column) in source.named_columns() {
            let copy = column.foreign_copy(options);
            if options.is_none()
                && let Some(existing) = self.get_column_mut(name)
            {
                if let Some(error) =
                    existing.merge_foreign_parent(&copy, name, overrides.contains(name))
                {
                    return Some(error);
                }
            } else {
                self.0.push(copy);
            }
        }
        None
    }
    /// PostgreSQL checks duplicates within the expanded declaration before
    /// merging it into the inherited prefix, preserving the parent's ordinal.
    pub(crate) fn merge_foreign_declarations(
        &mut self,
        declared: Self,
        overrides: &[ColumnName],
        failures: &mut Vec<String>,
    ) {
        let mut seen = HashSet::new();
        for column in declared.0 {
            let Some(name) = column.name() else { continue };
            if !seen.insert(name.clone()) {
                failures.push(format!("duplicate column {name}"));
                self.0.push(column);
                continue;
            }
            if let Some(parent) = self.get_column_mut(name) {
                failures.extend(parent.merge_foreign_declaration(column, overrides));
            } else {
                self.0.push(column);
            }
        }
    }
    /// append column definition
    pub fn push(&mut self, column: &ColumnDefinition) {
        self.0.push(column.clone());
    }
}

/// Identity of a logical table within an in-memory catalog lineage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TableId(u64);

impl TableId {
    #[cfg(test)]
    pub(crate) const fn for_test(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn storage_id(self) -> u64 {
        self.0
    }
    pub(crate) fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("table identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum GeneratedSequence {
    Staged(Box<CreateSequence>),
    Published(SequenceId),
}

impl GeneratedSequence {
    pub(crate) fn staged(definition: CreateSequence) -> Self {
        Self::Staged(Box::new(definition))
    }

    pub(crate) const fn published(id: SequenceId) -> Self {
        Self::Published(id)
    }

    pub(crate) fn staged_definition(&self) -> Option<&CreateSequence> {
        match self {
            Self::Staged(definition) => Some(definition.as_ref()),
            Self::Published(_) => None,
        }
    }

    pub(crate) fn publish(&mut self) {
        *self = Self::published(self.id());
    }

    pub(crate) fn id(&self) -> SequenceId {
        match self {
            Self::Staged(sequence) => sequence.id(),
            Self::Published(id) => *id,
        }
    }
}

/// `create table` SQL statement
#[derive(Debug, Clone)]
pub struct CreateTable {
    id: TableId,
    generated_sequences: Vec<GeneratedSequence>,
    generated_sequences_rejected: bool,
    target_rejected: bool,
    name: TableName,
    columns: ColumnCollection,
    access_method: Option<String>,
    relation: Option<Box<relation::Relation>>,
    resolved_tablespace: Option<TablespaceReference>,
    partitioned: bool,
    partition: bool,
    constraints: HashMap<ConstraintName, Constraint>,
    mode: CreateTableMode,
    temporary: bool,
    source: SourcePathWithSpan,
}

/// Validated definitions for a CREATE TABLE catalog update.
#[derive(Debug, derive_getters::Getters)]
pub struct PreparedTableCreation {
    name: FullName,
    table: Table,
    indexes: Vec<CreateIndex>,
    partition_indexes: PartitionIndexPlan,
}

enum ValidatedTableTablespace {
    NotApplicable,
    Resolved(TablespaceId),
}

impl ValidatedTableTablespace {
    pub(crate) const fn id(&self) -> Option<TablespaceId> {
        if let Self::Resolved(id) = self {
            Some(*id)
        } else {
            None
        }
    }
}

impl CreateTable {
    pub(crate) fn sequence_view(&self) -> GeneratedSequenceView<'_> {
        GeneratedSequenceView::new(&self.generated_sequences)
    }

    pub(crate) fn catalog_generated_sequences(&self) -> TableGeneratedSequences {
        TableGeneratedSequences::from_definitions(&self.generated_sequences)
    }

    pub(crate) const fn generated_sequences_rejected(&self) -> bool {
        self.generated_sequences_rejected
    }

    pub(crate) const fn target_rejected(&self) -> bool {
        self.target_rejected
    }

    pub(crate) fn access_method(&self) -> Option<&str> {
        self.access_method.as_deref()
    }

    pub(crate) fn relation(&self) -> Option<&Relation> {
        self.relation.as_deref()
    }

    pub(crate) const fn creation_tablespace(&self) -> Option<&TablespaceReference> {
        self.resolved_tablespace.as_ref()
    }

    pub(crate) const fn constraint_view(&self) -> TableConstraintView<'_> {
        TableConstraintView::new(&self.constraints)
    }

    pub(crate) fn catalog_constraints(&self) -> TableConstraints {
        TableConstraints::from_definitions(&self.constraints)
    }

    pub(super) fn retain_access_method(&mut self, method: Option<String>) {
        self.access_method = method;
    }
}

impl GetSourcePathWithSpan for CreateTable {
    fn get_source_path_with_span(&self) -> &SourcePathWithSpan {
        &self.source
    }
}

impl CreateTable {
    /// Whether this table is partitioned.
    pub const fn is_partitioned(&self) -> bool {
        self.partitioned
    }

    /// Whether this table is itself a partition.
    pub const fn is_partition(&self) -> bool {
        self.partition
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.columns.visit_references(visitor)?;
        for constraint in self.constraints.values() {
            constraint.visit_references(visitor)?;
        }
        Ok(())
    }

    pub(crate) const fn declared_columns(&self) -> &ColumnCollection {
        &self.columns
    }

    pub(crate) fn has_constraint_name(&self, name: &str) -> bool {
        self.constraint(name).is_some() || self.columns.has_check_name(name)
    }

    pub(crate) fn replace_declared_column(&mut self, column: &ColumnDefinition) {
        let name = column.name().as_ref().expect("declared column name");
        *self.columns.get_column_mut(name).expect("declared column") = column.clone();
    }

    pub(crate) fn retain_generated_sequences(&mut self, sequences: Vec<CreateSequence>) {
        self.generated_sequences = sequences
            .into_iter()
            .map(GeneratedSequence::staged)
            .collect();
    }

    pub(crate) fn has_staged_generated_sequences(&self) -> bool {
        self.generated_sequences
            .iter()
            .any(|sequence| sequence.staged_definition().is_some())
    }

    #[cfg(test)]
    pub(crate) fn staged_generated_sequence(&self, name: &FullName) -> Option<&CreateSequence> {
        self.generated_sequences
            .iter()
            .filter_map(GeneratedSequence::staged_definition)
            .find(|sequence| sequence.name() == name)
    }

    /// Whether analyzed declarations and generated sequences permit catalog application.
    pub(crate) fn declarations_can_apply(&self) -> bool {
        !self.target_rejected
            && !self.generated_sequences_rejected
            && self.relation.as_ref().is_none_or(|r| r.valid())
            && self.columns.declarations_can_apply()
            && self.constraints.values().all(|constraint| {
                if let Constraint::Foreign(key) = constraint {
                    key.can_publish_to_postgres_catalog()
                } else {
                    constraint.declaration_validation_passed()
                }
            })
    }

    /// Retained columns in catalog order.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnDefinition> {
        self.columns.columns()
    }

    /// In-memory identity of this logical table.
    #[must_use]
    pub const fn id(&self) -> TableId {
        self.id
    }

    /// new instance with column definitions
    #[must_use]
    pub fn new(
        name: &TableName,
        columns: Vec<ColumnDefinition>,
        mode: CreateTableMode,
        temporary: bool,
        source: &SourcePathWithSpan,
    ) -> Self {
        Self {
            name: name.clone(),
            id: TableId::allocate(),
            generated_sequences: Vec::new(),
            generated_sequences_rejected: false,
            target_rejected: false,
            columns: ColumnCollection(columns),
            access_method: None,
            relation: None,
            resolved_tablespace: None,
            partitioned: false,
            partition: false,
            constraints: Default::default(),
            mode,
            temporary,
            source: source.clone(),
        }
    }

    pub(crate) fn bind_tablespace(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if context.dialect() == Dialect::postgres() {
            self.resolved_tablespace =
                Some(TableDeclaration::from_create_table(self).resolve_tablespace(context)?);
        }
        Ok(())
    }

    /// Analyze the table and its generated objects before catalog application.
    ///
    /// A rejected declaration or a legal skip produces no creation plan.
    ///
    /// # Errors
    /// Returns an error if analysis or diagnostic delivery fails.
    pub fn prepare_creation(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<Option<PreparedTableCreation>, AnalysisError> {
        let mut create_table = Table::from_create_table(self, context);
        if context.dialect() == Dialect::postgres() && !create_table.declarations_can_apply() {
            return Ok(None);
        }
        let name =
            context.creation_name(create_table.name().full_name(), create_table.temporary())?;
        if !context.permits_relation_creation(
            &name,
            Kind::table(),
            create_table.mode().if_not_exists(),
            false,
        )? {
            return Ok(None);
        }
        let mut indexes = if context.dialect() == Dialect::postgres() {
            create_table.declared_indexes(&name)?
        } else {
            Vec::new()
        };
        for index in &indexes {
            if index.name() == &name {
                let span = *GetSourcePathWithSpan::get_source_path_with_span(&create_table).span();
                context.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    &name,
                    Kind::index(),
                    Kind::table(),
                    &span,
                )))?;
                return Ok(None);
            }
            if !context.permits_relation_creation(index.name(), Kind::index(), false, false)? {
                return Ok(None);
            }
        }
        let Some(tablespace) = Self::validate_tablespaces(&create_table, &mut indexes, context)?
        else {
            return Ok(None);
        };
        let partition_indexes = if let Some(DependencyIdentity::Table(parent)) =
            create_table.partition_parent()
            && let Some((_, parent)) = context.get_table_by_id(*parent)
        {
            let parent = parent.clone();
            let Some(plan) =
                PartitionIndexPlan::analyze(&parent, &name, &create_table, &indexes, context)?
            else {
                return Ok(None);
            };
            plan
        } else {
            PartitionIndexPlan::default()
        };
        if let Some(id) = tablespace.id() {
            create_table.set_resolved_tablespace(id);
        }
        Ok(Some(PreparedTableCreation {
            name,
            table: create_table,
            indexes,
            partition_indexes,
        }))
    }

    fn validate_tablespaces(
        table: &Table,
        indexes: &mut [CreateIndex],
        context: &mut impl ParseContext,
    ) -> Result<Option<ValidatedTableTablespace>, AnalysisError> {
        if context.dialect() != Dialect::postgres() {
            return Ok(Some(ValidatedTableTablespace::NotApplicable));
        }
        let tablespace = TableDeclaration::from_catalog_table(table)
            .resolve_tablespace(context)?
            .id();
        let mut indexes_valid = true;
        for index in indexes {
            indexes_valid &= index.bind_tablespace(table.temporary(), context)?;
        }
        if indexes_valid {
            Ok(tablespace.map(ValidatedTableTablespace::Resolved))
        } else {
            Ok(None)
        }
    }

    /// get table name
    #[must_use]
    pub const fn name(&self) -> &TableName {
        &self.name
    }

    /// get [`CreateTableMode`]
    pub const fn mode(&self) -> &CreateTableMode {
        &self.mode
    }

    /// is temporary table
    pub const fn temporary(&self) -> bool {
        self.temporary
    }

    /// get column definition by column name
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<&ColumnDefinition> {
        self.columns.get_column_def(column_name)
    }

    /// Look up a column definition by *original* column name, ignoring the first `skip_count` columns.
    ///
    /// This is used to implement `PostgreSQL`'s behavior for a table alias with a column alias list:
    ///
    /// ```sql
    /// SELECT ... FROM users AS u(id, name);
    /// ```
    ///
    /// When a column alias list is present, the original names of the first N columns (N = the length
    /// of the alias list) are not visible through that alias. Only the alias names are visible for
    /// those columns. Columns after the first N keep their original names.
    ///
    /// For example, if `users` has at least two columns and the 1st column is named `user_id`,
    /// then `u.user_id` is not accessible when `skip_count >= 1` (e.g. `u(id, name)` makes `skip_count = 2`).
    /// However, columns after the first `skip_count` columns are still accessible by their original names.
    ///
    #[must_use]
    pub fn get_column_def_with_skip_count(
        &self,
        column_name: &ColumnName,
        skip_count: usize,
    ) -> Option<&ColumnDefinition> {
        self.columns
            .get_column_def_with_skip_count(column_name, skip_count)
    }

    /// get column definition by index
    #[must_use]
    pub fn get_column_at(&self, column_index: usize) -> Option<&ColumnDefinition> {
        self.columns.get_at(column_index)
    }

    /// check column existing
    #[must_use]
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.columns.has_column(column)
    }
}

impl CreateTable {
    pub(crate) fn apply_primary_key_nullability(&mut self) {
        self.columns.apply_inline_primary_key_nullability();
        let keys: Vec<_> = self.primary_key_columns().into_iter().cloned().collect();
        for key in keys {
            if let Some(column) = self.columns.get_column_mut(&key) {
                column.set_not_null(Some(true));
            }
        }
    }

    /// Whether a table or inline constraint has this SQL-visible name.
    pub fn has_stored_constraint_name(&self, name: &str) -> bool {
        ConstraintNames::has_stored_name(&self.columns, &self.constraints, name)
    }

    pub(crate) fn apply_not_null_constraint(&mut self, constraint: &Constraint) {
        self.columns.apply_not_null_constraint(constraint);
    }

    pub(crate) fn record_declared_constraint(
        &mut self,
        constraint: &Constraint,
    ) -> Result<(), AnalysisError> {
        Constraint::record_declaration(&mut self.constraints, constraint)
    }
}

#[cfg(test)]
mod test_create_result_and_catalog_retain_composite_and_unnamed_foreign_keys {
    use crate::{
        context::TableInfoRead, names::ColumnName, test_helpers, test_helpers::apply_ownership_sql,
    };

    #[test]
    fn create_result_and_catalog_retain_composite_and_unnamed_foreign_keys()
    -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE a.parent(x integer, y integer, PRIMARY KEY(x,y), UNIQUE(y,x))",
        );
        let pair = apply_ownership_sql(
            context,
            "CREATE TABLE a.child(x integer, y integer, CONSTRAINT fk FOREIGN KEY(y,x) REFERENCES parent(y,x), FOREIGN KEY(x,y) REFERENCES parent, FOREIGN KEY(y,x) REFERENCES parent(y,x))",
        )?;
        let result = pair.ast().as_create_table().unwrap();
        assert_eq!(result.foreign_keys().count(), 3);
        let constraint = result.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(
            constraint.source_columns(),
            &[ColumnName::from("y"), ColumnName::from("x")]
        );
        assert_eq!(
            constraint.target_columns(),
            Some([ColumnName::from("y"), ColumnName::from("x")].as_slice())
        );
        let context = pair.into_context();
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        assert_eq!(child.foreign_keys().count(), 3);
        assert_eq!(
            child
                .foreign_keys()
                .filter(|key| key.name().is_empty())
                .count(),
            2
        );
        assert!(child.foreign_keys().any(|key| key.target_columns()
            == Some([ColumnName::from("x"), ColumnName::from("y")].as_slice())));
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            ["foreign_key_supporting_index_ambiguous"; 2]
        );
        Ok(())
    }
}

impl CreateTable {
    /// Inspect analyzed table CHECK constraints, including unnamed and rejected definitions.
    pub fn checks(&self) -> impl Iterator<Item = &CheckConstraint> {
        self.constraints.values().filter_map(Constraint::as_check)
    }

    /// Inspect retained table-level foreign keys, including unnamed declarations.
    ///
    /// Iteration order is unspecified; column order within each key is retained.
    pub fn foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyConstraint> {
        self.constraints
            .values()
            .filter_map(Constraint::as_foreign_key)
    }

    // Called by SchemaCatalog::store_table before publication. Initial installation
    // and edits that can shift a column or declaration invalidate both position
    // maps. A rename changes only a key, so cloned layers retain their positions.
}

impl CreateTable {
    /// Look up an explicitly named table constraint.
    pub fn constraint(&self, name: &str) -> Option<&Constraint> {
        self.constraints
            .get(name)
            .filter(|constraint| constraint.name() == name)
    }

    /// get primary key column names
    #[must_use]
    pub fn primary_key_columns(&self) -> Vec<&ColumnName> {
        TableDeclaration::from_create_table(self).primary_key_columns()
    }
}

/// `DROP TABLE` statement
#[derive(Debug, Clone)]
pub struct DropTable {
    plan: Option<ddl::PostgresDropTable>,
    if_exists: bool,
    table_names: Vec<TableName>,
    cascade: bool,
}

impl DropTable {
    /// Create a `DROP TABLE` statement.
    #[must_use]
    pub fn new(table_names: &[TableName], if_exists: bool, cascade: bool) -> Self {
        Self {
            if_exists,
            plan: None,
            table_names: table_names.to_vec(),
            cascade,
        }
    }

    pub(crate) const fn postgres_plan(&self) -> Option<&ddl::PostgresDropTable> {
        self.plan.as_ref()
    }

    /// True when `IF EXISTS` or same meaning specified.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// get target table name.
    pub fn table_names(&self) -> &[TableName] {
        &self.table_names
    }

    /// get cascade
    pub const fn cascade(&self) -> bool {
        self.cascade
    }

    /// get restrict
    pub const fn restrict(&self) -> bool {
        !self.cascade
    }
}

impl CreateTable {
    pub(crate) fn check_reference_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        self.declared_columns()
            .check_reference_columns(context, requested, columns)
    }
}
impl ColumnCollection {
    pub(crate) fn check_reference_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        let mut valid = true;
        for column in columns {
            if self
                .find_column(column, context.dialect() == Dialect::sqlite())
                .is_none()
            {
                valid = false;
                context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                    requested, column,
                ))?;
            }
        }
        Ok(valid)
    }
}

#[cfg(test)]
mod test_foreign_key_reference_columns {
    use crate::{context::TableInfoRead, test_helpers, test_helpers::apply_ownership_sql};

    #[test]
    fn omitted_reference_columns_require_a_postgres_primary_key() -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE a.parent(id integer)",
        );
        let pair = apply_ownership_sql(
            context,
            "CREATE TABLE a.child(parent_id integer, FOREIGN KEY(parent_id) REFERENCES parent)",
        )?;
        let context = pair.into_context();
        assert_eq!(
            context.problems().len(),
            1,
            "missing primary key must produce a structured diagnostic"
        );
        assert_eq!(
            context.problems()[0].code(),
            "foreign_key_referenced_primary_key_missing"
        );
        assert!(
            context
                .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
                .is_none()
        );
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_foreign_key_source_columns_ignore_ascii_case() -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply_sqlite(
            test_helpers::foreign_keys_sqlite_context(),
            "CREATE TABLE parent(id PRIMARY KEY)",
        );
        let sql =
            r#"CREATE TABLE child("ID", CONSTRAINT fk FOREIGN KEY("id") REFERENCES parent(id))"#;
        let context = test_helpers::foreign_keys_apply_sqlite(context, sql);
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("main", "child").full_name())
            .unwrap();
        assert!(
            child
                .constraint("fk")
                .unwrap()
                .as_foreign_key()
                .unwrap()
                .reference_validation_passed()
        );
        let oracle = ::rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch("CREATE TABLE parent(id PRIMARY KEY)")?;
        oracle.execute_batch(sql)?;
        Ok(())
    }
}

impl CreateTable {
    pub(crate) fn declared_indexes(
        &self,
        name: &FullName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        TableDeclaration::from_create_table(self).declared_indexes(name)
    }

    pub(crate) fn name_explicit_not_null_constraints(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
    ) {
        ConstraintNames::name_explicit_not_null_constraints(
            context,
            identity,
            &mut self.columns,
            &mut self.constraints,
        );
    }

    pub(crate) fn retain_primary_key_not_null_names(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
    ) -> Result<(), AnalysisError> {
        if context.dialect() != Dialect::postgres()
            || !ConstraintNames::supports_named_not_null(context)
        {
            return Ok(());
        }
        let keys = TableDeclaration::from_create_table(self).primary_key_column_names();
        ConstraintNames::retain_primary_key_not_null_names(
            context,
            identity,
            &self.name,
            &mut self.columns,
            &mut self.constraints,
            &keys,
        )
    }

    pub(crate) fn permits_generated_sequence_creation(
        &self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
    ) -> Result<bool, AnalysisError> {
        TableDeclaration::from_create_table(self)
            .permits_generated_sequence_creation(context, indexes)
    }

    pub(crate) fn retained_primary_key_identity(&self) -> Option<&str> {
        TableDeclaration::from_create_table(self).retained_primary_key_identity()
    }

    pub(crate) fn catalog_constraint(&self, identity: &str) -> Option<&Constraint> {
        self.constraints.get(identity)
    }
}
