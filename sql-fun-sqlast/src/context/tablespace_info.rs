//! Context services for PostgreSQL tablespaces.
use ::sql_fun_core::analysis_problem::TablespaceProblem;

use crate::{
    catalog_objects::{Tablespace, TablespaceId},
    context::{ParseContext, dependency::DependencyIdentity},
    sem::{AnalysisError, AnalysisProblem, TablespaceChange, TablespaceReference},
};

/// Read effective tablespace identities and relation assignments.
pub trait TablespaceInfoRead {
    /// Look up a PostgreSQL tablespace by its canonical name.
    fn tablespace(&self, _name: &str) -> Option<&Tablespace>;

    /// Resolve a PostgreSQL tablespace identity in the effective catalog.
    fn tablespace_by_id(&self, _id: TablespaceId) -> Option<&Tablespace>;

    /// Visit the effective inventory for external listing.
    #[doc(hidden)]
    fn visit_tablespaces(&self, visit: &mut dyn FnMut(&Tablespace));

    /// Look up the tablespace recorded for a relation.
    fn relation_tablespace(&self, _relation: &DependencyIdentity) -> Option<TablespaceId>;
}

/// Resolve and publish tablespace changes.
pub trait TablespaceInfoWrite: TablespaceInfoRead + Sized {
    /// Explicit default tablespace configured by the current schema input.
    fn configured_tablespace(&self, _temporary: bool) -> Option<TablespaceId>;

    /// Resolve a TABLESPACE clause or apply the current relation default.
    fn resolve_tablespace(
        &mut self,
        declared: Option<&str>,
        temporary: bool,
        inherited: Option<TablespaceId>,
    ) -> Result<Option<TablespaceId>, AnalysisError>
    where
        Self: ParseContext,
    {
        let id = if let Some(name) = declared {
            return Ok(TablespaceReference::destination(name, self)?.id());
        } else {
            match inherited {
                Some(id) if id != TablespaceId::PG_DEFAULT => id,
                _ => self
                    .configured_tablespace(temporary)
                    .unwrap_or(TablespaceId::PG_DEFAULT),
            }
        };
        if id == TablespaceId::GLOBAL {
            self.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::SharedOnly,
            ))?;
            return Ok(None);
        }
        Ok(Some(id))
    }

    /// Register the tablespace of a published relation.
    fn register_relation_tablespace(
        &mut self,
        _member: DependencyIdentity,
        _tablespace: TablespaceId,
    );

    /// Apply a validated PostgreSQL tablespace statement.
    fn apply_tablespace(self, statement: &TablespaceChange) -> Result<Self, AnalysisError>;
}
