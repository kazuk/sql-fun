use crate::sem::ColumnRename;
use sql_fun_core::IVec;

use crate::{
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{AnalysisError, CreateIndex, ImplicitChange, create_index::IndexElementCollection},
};

#[derive(Debug, Clone)]
pub struct UniqueConstraint {
    name: String,
    table: Option<TableName>,
    keys: IVec<ColumnName>,
    without_overlaps: bool,
    applicable: bool,
    deferrable: bool,
    inline: bool,
}

impl UniqueConstraint {
    pub(super) fn rename(&mut self, name: &str) {
        self.name = name.to_owned();
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            let mut keys: Vec<_> = self.keys.iter().cloned().collect();
            rename.rename_names(&mut keys);
            self.keys = keys.into();
        }
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if let Some(table) = &mut self.table {
            table.rename_reference(old, new);
        }
    }

    /// Columns of the unique key in declaration order.
    pub fn key_columns(&self) -> Vec<ColumnName> {
        self.keys.iter().cloned().collect()
    }

    pub(crate) fn matches_columns(&self, columns: &[ColumnName]) -> bool {
        self.keys.len() == columns.len() && self.keys.iter().all(|name| columns.contains(name))
    }

    pub(crate) fn new(name: &str, table: &TableName, keys: &[ColumnName]) -> Self {
        Self {
            name: name.to_owned(),
            table: Some(table.clone()),
            keys: keys.to_vec().into(),
            without_overlaps: false,
            applicable: true,
            deferrable: false,
            inline: false,
        }
    }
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

    pub(super) const fn is_immediate(&self) -> bool {
        !self.deferrable
    }

    pub(super) const fn retain_deferrability(&mut self, deferrable: bool) {
        self.deferrable = deferrable;
    }

    pub(crate) const fn mark_temporal(&mut self, valid: bool) {
        self.without_overlaps = true;
        self.applicable = valid;
    }

    pub(crate) const fn can_apply(&self) -> bool {
        self.applicable
    }

    /// The final key column constrained by WITHOUT OVERLAPS.
    pub fn period_column(&self) -> Option<&ColumnName> {
        if self.without_overlaps {
            self.keys.last()
        } else {
            None
        }
    }

    pub fn implicit_changes(&self) -> Result<Vec<ImplicitChange>, AnalysisError> {
        let Some(table) = &self.table else {
            AnalysisError::raise_unexpected_none("constraint.table")?
        };
        let key_columns = IndexElementCollection::from_column_names(&self.keys);

        let mut index = CreateIndex::new(
            &FullName::new(
                &table.full_name().catalog().cloned(),
                &table.full_name().schema().cloned(),
                &LocalName::from(self.name.as_str()),
            ),
            table,
            &key_columns,
        );
        index.mark_constraint_owned();
        index.retain_deferrability(self.deferrable);
        if self.without_overlaps {
            index.set_access_method("gist");
        }
        Ok(vec![ImplicitChange::from(index)])
    }
}
