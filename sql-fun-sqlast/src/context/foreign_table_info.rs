use crate::sem::ForeignAction;
use crate::{
    names::FullName,
    sem::{AnalysisError, ForeignTableDefinition, ForeignTableId},
};
/// Effective foreign relation lookup without search-path expansion.
pub trait ForeignTableInfoRead {
    /// Visible definition at an exact catalog key.
    fn foreign_table(&self, _name: &FullName) -> Option<&ForeignTableDefinition> {
        None
    }
    /// Visible definition of an already bound relation.
    fn foreign_table_by_id(&self, _id: ForeignTableId) -> Option<&ForeignTableDefinition> {
        None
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
        actions: &[ForeignAction],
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
