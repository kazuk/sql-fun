use crate::{
    context::{
        ParseContext,
        dependency::{DependencyIdentity, DependencyTargets},
    },
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, CheckConstraint, ColumnCollection, ColumnConstraintTrait, ColumnDefinition,
        ColumnDrop, ColumnNullabilityConstraint, ColumnRename, Constraint, ConstraintNames,
        CreateIndex, DependencyExpression, ForeignKeyConstraint, InsertArbiter,
        PartitionConstraints, PartitionRow, PendingForeignKey, RelationRenamer, SemScalarExpr,
        TableExpression, TableForeignKey, TableId,
    },
};
use std::collections::HashMap;

/// Borrowed constraint operations shared by CREATE and installed tables.
#[derive(Clone, Copy)]
pub(crate) struct TableConstraintView<'a>(&'a HashMap<ConstraintName, Constraint>);

impl<'a> TableConstraintView<'a> {
    pub(crate) const fn new(constraints: &'a HashMap<ConstraintName, Constraint>) -> Self {
        Self(constraints)
    }

    pub(crate) fn primary_key_columns(self) -> Option<Vec<&'a ColumnName>> {
        self.0
            .values()
            .find_map(Constraint::as_primary_key_constraint)
            .map(|key| key.column_names())
    }

    pub(crate) fn unique_key_columns(self) -> impl Iterator<Item = Vec<ColumnName>> + 'a {
        self.0.values().filter_map(|constraint| {
            let columns = constraint.unique_key_columns();
            if columns.is_empty() {
                None
            } else {
                Some(columns)
            }
        })
    }

    pub(crate) fn matching_temporal_key(
        self,
        columns: &[ColumnName],
        primary_only: bool,
    ) -> Option<&'a str> {
        self.0
            .iter()
            .filter(|(_, constraint)| constraint.matches_temporal_key(columns, primary_only))
            .map(|(identity, _)| identity.as_str())
            .min()
    }

    pub(crate) fn declared_indexes(
        self,
        name: &FullName,
        id: TableId,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        let mut indexes = Vec::new();
        for constraint in self.0.values() {
            indexes.extend(constraint.catalog_indexes(name, id)?);
        }
        indexes.sort_unstable_by_key(CreateIndex::id);
        Ok(indexes)
    }

    pub(crate) fn retained_primary_key_identity(self) -> Option<&'a str> {
        self.0
            .iter()
            .find(|(_, key)| key.is_primary_key_constraint())
            .map(|(identity, _)| identity.as_str())
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TableConstraints(HashMap<ConstraintName, Constraint>);

impl TableConstraints {
    pub(crate) fn from_definitions(constraints: &HashMap<ConstraintName, Constraint>) -> Self {
        Self(constraints.clone())
    }

    pub(crate) const fn view(&self) -> TableConstraintView<'_> {
        TableConstraintView::new(&self.0)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Constraint> {
        self.0.get(name)
    }

    pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut Constraint> {
        self.0.get_mut(name)
    }

    pub(crate) fn remove(&mut self, name: &str) -> Option<Constraint> {
        self.0.remove(name)
    }

    pub(crate) fn insert(&mut self, name: &ConstraintName, constraint: &Constraint) {
        self.0.insert(name.clone(), constraint.clone());
    }

    pub(crate) fn retain_primary_key_not_null_names(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
        table: &TableName,
        columns: &mut ColumnCollection,
        keys: &[ColumnName],
    ) -> Result<(), AnalysisError> {
        ConstraintNames::retain_primary_key_not_null_names(
            context,
            identity,
            table,
            columns,
            &mut self.0,
            keys,
        )
    }

    pub(crate) fn name_explicit_not_null_constraints(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
        columns: &mut ColumnCollection,
    ) -> bool {
        ConstraintNames::name_explicit_not_null_constraints(context, identity, columns, &mut self.0)
    }

    pub(crate) fn has_stored_name(&self, columns: &ColumnCollection, name: &str) -> bool {
        ConstraintNames::has_stored_name(columns, &self.0, name)
    }

    pub(crate) fn named_not_null<'a>(
        &'a self,
        columns: &'a ColumnCollection,
        column: &ColumnName,
    ) -> Option<&'a ColumnNullabilityConstraint> {
        ConstraintNames::named_not_null(columns, &self.0, column)
    }

    pub(crate) fn record_declaration(
        &mut self,
        constraint: &Constraint,
    ) -> Result<(), AnalysisError> {
        Constraint::record_declaration(&mut self.0, constraint)
    }

    pub(crate) fn attach_foreign_keys(&mut self, parent: &Self) -> Result<(), AnalysisError> {
        for key in parent.foreign_keys() {
            if !self
                .foreign_keys()
                .any(|other| other.matches_inherited_key(key))
            {
                self.record_declaration(&Constraint::foreign(key))?;
            }
        }
        Ok(())
    }

    pub(crate) fn retain_inline_keys(&self, key: &ColumnName, column: &mut ColumnDefinition) {
        // Multiple inline declarations may have shared the removed index.
        let (mut primary, mut unique) = (false, false);
        for constraint in self.0.values().filter(|other| {
            other.is_inline_key() && other.unique_key_columns().first() == Some(key)
        }) {
            if constraint.is_primary_key_constraint() {
                primary = true;
            } else {
                unique = true;
            }
        }
        column.retain_inline_keys(primary, unique);
    }

    pub(crate) fn insert_arbiters(
        &self,
        destination: &TableName,
        columns: &[ColumnName],
    ) -> Vec<InsertArbiter> {
        self.0
            .values()
            .filter(|constraint| {
                constraint.matches_unique_columns(columns)
                    && !(constraint.is_inline_key() && constraint.name().is_empty())
            })
            .map(|constraint| InsertArbiter::table_constraint(destination, constraint))
            .collect()
    }

    pub(crate) fn remove_explicit_not_null(&mut self, column: &ColumnName) {
        self.0.retain(|_, constraint| !matches!(constraint, Constraint::NotNull(value, true) if value.column_name() == column));
    }

    pub(crate) fn validate_explicit_not_null(&mut self, column: &ColumnName) -> bool {
        let Some(value) = self.0.values_mut().find_map(|constraint| match constraint {
            Constraint::NotNull(value, true) if value.column_name() == column => Some(value),
            _ => None,
        }) else {
            return false;
        };
        value.mark_validated();
        true
    }

    pub(crate) fn explicit_not_null(
        &self,
        column: &ColumnName,
    ) -> Option<&ColumnNullabilityConstraint> {
        self.0.values().find_map(|constraint| match constraint {
            Constraint::NotNull(value, true) if value.column_name() == column => Some(value),
            _ => None,
        })
    }

    pub(crate) fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for constraint in self.0.values_mut() {
            constraint.rename_column(rename, owned)?;
        }
        Ok(())
    }

    pub(crate) fn declarations_can_apply(&self) -> bool {
        self.0.values().all(|constraint| {
            if let Constraint::Foreign(key) = constraint {
                key.can_publish_to_postgres_catalog()
            } else {
                constraint.declaration_validation_passed()
            }
        })
    }

    pub(crate) fn rename_expressions(
        &mut self,
        old: &TableName,
        new: &TableName,
        visitor: &mut RelationRenamer<'_>,
    ) -> Result<(), AnalysisError> {
        for constraint in self.0.values_mut() {
            if let Constraint::Exclusion(value) = constraint {
                value.rename_relation(old, new)?;
            }
            constraint.walk_check(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for constraint in self.0.values_mut() {
            constraint.rename_relation(old, new);
        }
    }

    pub(crate) fn checks(&self) -> impl Iterator<Item = &CheckConstraint> {
        self.0.values().filter_map(Constraint::as_check)
    }

    pub(crate) fn prepare_expressions(
        &mut self,
        collect: &mut impl FnMut(&SemScalarExpr) -> Result<DependencyTargets, AnalysisError>,
    ) -> Result<(), AnalysisError> {
        for expression in self
            .0
            .values_mut()
            .filter_map(Constraint::retained_check_mut)
        {
            expression.prepare(&mut *collect)?;
        }
        Ok(())
    }

    pub(crate) fn dependency_expressions(&self, table: TableId) -> Vec<DependencyExpression<'_>> {
        self.check_expressions()
            .map(|(name, expression)| {
                DependencyExpression::new(
                    DependencyIdentity::Constraint(table, name.into()),
                    expression,
                )
            })
            .collect()
    }

    pub(crate) fn check_expressions(&self) -> impl Iterator<Item = (&str, &TableExpression)> {
        self.0.iter().filter_map(|(name, constraint)| {
            let check = constraint.as_check().filter(|check| check.can_apply())?;
            Some((name.as_str(), check.retained_expression()))
        })
    }

    pub(crate) fn foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyConstraint> {
        self.0.values().filter_map(Constraint::as_foreign_key)
    }

    pub(crate) fn inherited_foreign_constraints(&self) -> Vec<Constraint> {
        self.foreign_keys().map(Constraint::foreign).collect()
    }

    pub(crate) fn foreign_key_dependency_identities(
        &self,
        table: TableId,
    ) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.0
            .iter()
            .filter(|(_, constraint)| constraint.as_foreign_key().is_some())
            .map(move |(name, _)| DependencyIdentity::Constraint(table, name.clone()))
    }

    pub(crate) fn has_foreign_keys(&self) -> bool {
        self.foreign_keys().next().is_some()
    }

    pub(crate) fn new_foreign_keys<'a>(
        &'a self,
        previous: Option<&'a Self>,
    ) -> impl Iterator<Item = TableForeignKey<'a>> + 'a {
        self.0.iter().filter_map(move |(identity, constraint)| {
            if let Some(previous) = previous
                && let Some(existing) = previous.0.get(identity)
                && existing.as_foreign_key().is_some()
            {
                return None;
            }
            Some(TableForeignKey::new(identity, constraint.as_foreign_key()?))
        })
    }

    pub(crate) fn pending_sqlite_foreign_keys(
        &self,
    ) -> impl Iterator<Item = PendingForeignKey<'_, &ConstraintName>> {
        self.0.iter().filter_map(|(identity, constraint)| {
            Some(PendingForeignKey::new(
                constraint.as_foreign_key()?.pending_sqlite_name()?,
                identity,
            ))
        })
    }

    #[cfg(test)]
    pub(crate) fn catalog_foreign_keys(
        &self,
    ) -> impl Iterator<Item = (&str, &ForeignKeyConstraint)> {
        self.0.iter().filter_map(|(identity, constraint)| {
            Some((identity.as_str(), constraint.as_foreign_key()?))
        })
    }

    pub(crate) fn stored_names(&self) -> impl Iterator<Item = &str> {
        self.0
            .values()
            .map(Constraint::name)
            .filter(|name| !name.is_empty())
    }

    pub(crate) fn named(&self) -> Vec<(&str, &Constraint)> {
        self.sorted()
            .into_iter()
            .filter(|(_, constraint)| !constraint.name().is_empty())
            .collect()
    }

    pub(crate) fn dependency_identities(
        &self,
        id: TableId,
    ) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.sorted()
            .into_iter()
            .map(move |(name, _)| DependencyIdentity::Constraint(id, name.into()))
    }

    pub(crate) fn named_constraint(&self, name: &str) -> Option<&Constraint> {
        self.get(name)
            .filter(|constraint| constraint.name() == name)
    }

    pub(crate) fn has_matching_inherited_check(&self, check: &CheckConstraint) -> bool {
        self.checks().any(|local| local.same_inherited_check(check))
    }

    pub(crate) fn cloned_sorted(&self) -> Vec<Constraint> {
        self.sorted()
            .into_iter()
            .map(|(_, constraint)| constraint.clone())
            .collect()
    }

    pub(crate) fn merge_inherited_checks(
        &self,
        row: &mut PartitionRow,
        local: &[CheckConstraint],
        result: &mut PartitionConstraints,
    ) -> Result<(), AnalysisError> {
        for check in self.checks().filter(|check| !check.no_inherit()) {
            result.merge_check(row, check.clone(), local)?;
        }
        Ok(())
    }

    fn sorted(&self) -> Vec<(&str, &Constraint)> {
        let mut constraints: Vec<_> = self
            .0
            .iter()
            .map(|(name, constraint)| (name.as_str(), constraint))
            .collect();
        constraints.sort_unstable_by(|left, right| left.0.cmp(right.0));
        constraints
    }

    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for (identity, constraint) in &self.0 {
            constraint.collect_drop_dependencies(context, change, owner, identity, owned)?;
        }
        Ok(())
    }

    pub(crate) fn reserve_names(&self, names: &mut ConstraintNames) {
        for constraint in self.0.values() {
            names.reserve(constraint.name());
        }
    }
}
