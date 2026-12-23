use crate::sem::ForeignActions;
use crate::{
    names::FullName,
    sem::{AnalysisError, ForeignTableDefinition, ForeignTableId},
};
/// Current catalog key and original definition of a visible foreign table.
pub struct ForeignTableBinding<'a>(&'a FullName, &'a ForeignTableDefinition);

impl<'a> ForeignTableBinding<'a> {
    /// Pair a catalog key with the definition stored there.
    pub const fn new(name: &'a FullName, table: &'a ForeignTableDefinition) -> Self {
        Self(name, table)
    }

    /// Effective qualified name.
    pub const fn name(&self) -> &'a FullName {
        self.0
    }

    /// Stored SQL definition.
    pub const fn definition(&self) -> &'a ForeignTableDefinition {
        self.1
    }
}

/// Effective foreign relation lookup without search-path expansion.
pub trait ForeignTableInfoRead {
    /// Visible definition at an exact catalog key.
    fn foreign_table(&self, _name: &FullName) -> Option<&ForeignTableDefinition> {
        None
    }
    /// Resolve a stable identity across catalog layers.
    fn foreign_table_binding(&self, _id: ForeignTableId) -> Option<ForeignTableBinding<'_>> {
        None
    }
    /// Visible definition of an already bound relation.
    fn foreign_table_by_id(&self, id: ForeignTableId) -> Option<&ForeignTableDefinition> {
        Some(self.foreign_table_binding(id)?.definition())
    }
}
/// Publication of analyzed foreign relations.
pub trait ForeignTableInfoWrite {
    /// Apply bound foreign-table operations to the catalog.
    ///
    /// # Errors
    /// Returns an error when a bound catalog object is absent.
    fn apply_foreign_table(
        &mut self,
        table: &ForeignTableDefinition,
        actions: &ForeignActions,
    ) -> Result<(), AnalysisError>;
    /// Publish the complete definition, row type and dependencies.
    ///
    /// # Errors
    /// Returns an error if dependency preparation fails.
    fn register_foreign_table(
        &mut self,
        definition: &ForeignTableDefinition,
    ) -> Result<(), AnalysisError>;
}
