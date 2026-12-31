use crate::{
    names::ConstraintName,
    sem::{ColumnCollection, ColumnRename, ParseContext, create_index::ConstraintIndex},
};
use ::sql_fun_core::IVec;

use crate::{
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AnalysisError, CreateIndex, ImplicitChange, IndexId, create_index::IndexElementCollection,
    },
};

/// analyzed primary key constraint
#[derive(Debug, Clone)]
pub struct PrimaryKeyConstraint {
    name: ConstraintName,
    keys: IVec<ColumnName>,
    index: ConstraintIndex,
    applicable: bool,
    deferrable: bool,
    inline: bool,
}

impl PrimaryKeyConstraint {
    pub(super) fn bind_key_collations<'a>(
        &mut self,
        collations: impl Iterator<Item = Option<&'a str>>,
        context: &impl ParseContext,
    ) {
        self.index
            .bind_key_collations(&self.keys, collations, context);
    }

    pub(super) fn supports_sqlite_foreign_key(
        &self,
        columns: &[ColumnName],
        parent: &ColumnCollection,
    ) -> bool {
        self.index
            .supports_sqlite_foreign_key(&self.keys, columns, parent)
    }

    pub(super) fn bind_index(&mut self, table: &ColumnCollection, context: &impl ParseContext) {
        self.index.bind(&self.keys, table, context);
    }

    pub(super) const fn bind_partition_index(&mut self, id: IndexId, parent: Option<IndexId>) {
        self.index.bind_partition(id, parent);
    }

    pub(super) fn rename(&mut self, name: &str) {
        self.name = name.into();
    }

    pub(crate) fn column_names(&self) -> Vec<&ColumnName> {
        self.keys.iter().collect()
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            let mut keys: Vec<_> = self.keys.iter().cloned().collect();
            rename.rename_names(&mut keys);
            self.keys = keys.into();
            self.index.rename_key_columns(rename);
        }
    }

    pub(crate) fn new(name: &str, keys: &[ColumnName]) -> Self {
        Self {
            name: name.into(),
            keys: keys.to_vec().into(),
            index: ConstraintIndex::default(),
            applicable: true,
            deferrable: false,
            inline: false,
        }
    }
    /// primary key name
    #[must_use]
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
            self.keys.last()
        } else {
            None
        }
    }

    /// returns index definition for this primary key
    pub fn implicit_changes(
        &self,
        table: &TableName,
    ) -> Result<Vec<ImplicitChange>, AnalysisError> {
        let key_columns = IndexElementCollection::from_column_names(&self.keys);

        let mut index = CreateIndex::with_id(
            &FullName::new(
                &table.full_name().catalog().cloned(),
                &table.full_name().schema().cloned(),
                &LocalName::from(self.catalog_identity().as_str()),
            ),
            table,
            &key_columns,
            self.index.id(),
        );
        index.mark_constraint_owned();
        index.retain_deferrability(self.deferrable);
        self.index.apply(&mut index);
        Ok(vec![ImplicitChange::from(index)])
    }

    /// list of primary key columns
    #[must_use]
    pub const fn keys(&self) -> &IVec<ColumnName> {
        &self.keys
    }
}
