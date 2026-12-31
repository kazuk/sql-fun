use crate::{
    names::ConstraintName,
    sem::{
        ColumnCollection, ColumnRename, ForeignKeyRef, ParseContext, create_index::ConstraintIndex,
    },
};

use crate::{
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{AnalysisError, CreateIndex, ImplicitChange, IndexId},
};

/// Analyzed table-level unique constraint.
#[derive(Debug, Clone)]
pub struct UniqueConstraint {
    name: ConstraintName,
    index: ConstraintIndex,
    applicable: bool,
    deferrable: bool,
    inline: bool,
}

impl UniqueConstraint {
    pub(super) fn bind_key_collations<'a>(
        &mut self,
        collations: impl Iterator<Item = Option<&'a str>>,
        context: &impl ParseContext,
    ) {
        self.index.bind_key_collations(collations, context);
    }

    pub(super) fn supports_sqlite_foreign_key(
        &self,
        fk: &ForeignKeyRef<'_>,
        parent: &ColumnCollection,
    ) -> bool {
        self.index.supports_sqlite_foreign_key(fk, parent)
    }

    pub(super) fn bind_index(&mut self, table: &ColumnCollection, context: &impl ParseContext) {
        self.index.bind(table, context);
    }

    pub(super) const fn bind_partition_index(&mut self, id: IndexId, parent: Option<IndexId>) {
        self.index.bind_partition(id, parent);
    }

    pub(super) fn rename(&mut self, name: &str) {
        self.name = name.into();
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            self.index.rename_key_columns(rename);
        }
    }

    /// Columns of the unique key in declaration order.
    pub fn key_columns(&self) -> Vec<ColumnName> {
        self.index.keys().key_column_names().cloned().collect()
    }

    pub(crate) fn matches_columns(&self, columns: &[ColumnName]) -> bool {
        self.index.keys().key_column_names().count() == columns.len()
            && self
                .index
                .keys()
                .key_column_names()
                .all(|name| columns.contains(name))
    }

    pub(crate) fn new(name: &str, keys: &[ColumnName]) -> Self {
        Self {
            name: name.into(),
            index: ConstraintIndex::new(keys),
            applicable: true,
            deferrable: false,
            inline: false,
        }
    }
    /// Constraint name, or an empty string for an unnamed constraint.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(super) const fn mark_inline(&mut self) {
        self.inline = true;
    }

    pub(super) const fn is_inline(&self) -> bool {
        self.inline
    }

    /// Whether the constraint may be deferred.
    pub const fn is_deferrable(&self) -> bool {
        self.deferrable
    }

    pub(crate) fn catalog_identity(&self) -> String {
        self.index.catalog_identity(&self.name)
    }

    pub(super) fn retain_tablespace(&mut self, name: Option<&str>) {
        self.index.retain_tablespace(name);
    }

    pub(super) const fn retain_deferrability(&mut self, deferrable: bool) {
        self.deferrable = deferrable;
    }

    pub(crate) const fn mark_temporal(&mut self, valid: bool) {
        self.index.mark_temporal();
        self.applicable = valid;
    }

    pub(crate) const fn can_apply(&self) -> bool {
        self.applicable
    }

    /// The final key column constrained by WITHOUT OVERLAPS.
    pub fn period_column(&self) -> Option<&ColumnName> {
        if self.index.temporal() {
            self.index.keys().key_column_names().next_back()
        } else {
            None
        }
    }

    /// Returns the implicit index creation for this unique constraint.
    pub fn implicit_changes(
        &self,
        table: &TableName,
    ) -> Result<Vec<ImplicitChange>, AnalysisError> {
        let mut index = CreateIndex::with_id(
            &FullName::new(
                &table.full_name().catalog().cloned(),
                &table.full_name().schema().cloned(),
                &LocalName::from(self.catalog_identity().as_str()),
            ),
            table,
            self.index.keys(),
            self.index.id(),
        );
        index.mark_constraint_owned();
        index.retain_deferrability(self.deferrable);
        self.index.apply(&mut index);
        Ok(vec![ImplicitChange::from(index)])
    }
}
