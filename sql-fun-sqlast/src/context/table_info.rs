use crate::context::dependency::DependencyIdentity;
use crate::{
    names::FullName,
    sem::{AlterTable, AnalysisError, CreateTable, DropTable, SemAst, TableAlterRequest, TableId},
};

/// get table definition
pub trait TableInfoRead {
    /// Direct inheritance children, excluding partition attachments.
    fn inheritance_children(&self, _parent: &DependencyIdentity) -> &[DependencyIdentity] {
        &[]
    }

    /// Direct partitions in the effective catalog.
    fn partition_children(&self, _parent: &DependencyIdentity) -> &[DependencyIdentity] {
        &[]
    }

    /// Resolve a visible table identity in the effective catalog.
    fn get_table_by_id(&self, _id: TableId) -> Option<(&FullName, &CreateTable)> {
        None
    }

    /// get `CREATE TABLE` statement by `full_name`
    fn get_table_impl(&self, key: &FullName) -> Option<&CreateTable>;
}

/// Successful ALTER TABLE application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlterTableApplication {
    /// The catalog and statement history were updated together.
    Applied,
    /// A legal skip left the catalog and history unchanged.
    NoOp,
}

/// Failure to apply a supported ALTER TABLE operation.
#[derive(Debug, ::thiserror::Error)]
pub enum AlterTableApplicationError {
    /// Semantic validation rejected the operation. Diagnostics use the context's reporting path.
    #[error("ALTER TABLE rejected")]
    Rejected,
    /// Catalog preparation or diagnostic delivery failed.
    #[error(transparent)]
    Fatal(#[from] AnalysisError),
}

/// table information writer
pub trait TableInfoWrite
where
    Self: Sized,
{
    /// Run a table alteration with a writable child catalog when available.
    /// Analysis-only contexts without catalog storage use the semantic handlers directly.
    #[deprecated(note = "optional scheduling is being replaced by mandatory derived catalog execution")]
    fn execute_table_alter(
        &mut self,
        _request: TableAlterRequest<'_>,
    ) -> Option<Result<SemAst, AnalysisError>> {
        None
    }

    /// Apply an analyzed ALTER TABLE to the current catalog.
    ///
    /// Rejection and fatal failures leave the effective catalog and history unchanged.
    /// Diagnostics are delivered through the context independently of the outcome.
    ///
    /// # Errors
    /// Returns the semantic rejection or fatal failure.
    ///
    /// # Panics
    /// Operations with unimplemented application paths can panic.
    fn apply_alter_table(
        &mut self,
        alter_table: &AlterTable,
    ) -> Result<AlterTableApplication, AlterTableApplicationError>;

    /// Apply a validated PostgreSQL table removal or record SQLite drop metadata.
    ///
    /// PostgreSQL statements with an inapplicable removal plan leave the catalog intact.
    fn apply_drop_table(self, drop_table: &DropTable) -> Result<Self, AnalysisError>;

    /// Register dependencies for the new table after its indexes become visible.
    fn register_created_table_dependencies(
        &mut self,
        _name: &FullName,
        _table: &CreateTable,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// insert create table statement
    fn insert_create_table(&mut self, name: &FullName, create_table: &CreateTable);
}
