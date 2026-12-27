//! Context services for PostgreSQL tablespaces.

use crate::{
    catalog_objects::{Tablespace, TablespaceId},
    context::dependency::DependencyIdentity,
    sem::{AnalysisError, TablespaceChange},
};

/// Read effective tablespace catalog entries.
pub trait TablespaceInfoRead {
    /// Look up a PostgreSQL tablespace by its canonical name.
    fn tablespace(&self, _name: &str) -> Option<&Tablespace>;

    /// Resolve a PostgreSQL tablespace identity in the effective catalog.
    fn tablespace_by_id(&self, _id: TablespaceId) -> Option<&Tablespace>;

    /// Visit the effective inventory for external listing.
    #[doc(hidden)]
    fn visit_tablespaces(&self, visit: &mut dyn FnMut(&Tablespace));
}

/// Publish tablespace changes.
pub trait TablespaceInfoWrite: TablespaceInfoRead + Sized {
    /// Register the tablespace of a published relation.
    fn register_relation_tablespace(
        &mut self,
        _member: DependencyIdentity,
        _tablespace: TablespaceId,
    );

    /// Apply a validated PostgreSQL tablespace statement.
    fn apply_tablespace(self, statement: &TablespaceChange) -> Result<Self, AnalysisError>;
}
