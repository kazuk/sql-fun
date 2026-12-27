//! Context services for PostgreSQL tablespaces.

use crate::{
    catalog_objects::{Tablespace, TablespaceId},
    context::{ParseContext, dependency::DependencyIdentity},
    sem::{AnalysisError, AnalysisProblem, TablespaceChange, TablespaceReference},
};

/// Read effective tablespace identities and placements.
pub trait TablespaceInfoRead {
    /// Look up a PostgreSQL tablespace by its canonical name.
    fn tablespace(&self, _name: &str) -> Option<&Tablespace> {
        None
    }

    /// Resolve a PostgreSQL tablespace identity in the effective catalog.
    fn tablespace_by_id(&self, _id: TablespaceId) -> Option<&Tablespace> {
        None
    }

    /// Look up the placement recorded for a relation.
    fn relation_tablespace(&self, _relation: &DependencyIdentity) -> Option<TablespaceId> {
        None
    }
}

/// Resolve and publish tablespace changes.
pub trait TablespaceInfoWrite: TablespaceInfoRead + Sized {
    /// Explicit default placement configured by the current schema input.
    fn configured_tablespace(&self, _temporary: bool) -> Option<TablespaceId> {
        None
    }

    /// Resolve a placement clause or apply the current relation default.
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
                "only shared relations can be placed in pg_global".to_owned(),
            ))?;
            return Ok(None);
        }
        Ok(Some(id))
    }

    /// Resolve creation placement and reject the database default when
    /// a partitioned relation explicitly selects it.
    fn resolve_creation_tablespace(
        &mut self,
        declared: Option<&str>,
        temporary: bool,
        inherited: Option<TablespaceId>,
        partitioned: bool,
    ) -> Result<Option<TablespaceId>, AnalysisError>
    where
        Self: ParseContext,
    {
        let placement = self.resolve_tablespace(declared, temporary, inherited)?;
        if partitioned
            && placement == Some(TablespaceId::PG_DEFAULT)
            && (declared.is_some() || self.configured_tablespace(temporary).is_some())
        {
            self.report_analysis_problem(AnalysisProblem::Tablespace(
                "cannot specify default tablespace for partitioned relations".to_owned(),
            ))?;
            return Ok(None);
        }
        Ok(placement)
    }

    /// Place a published relation in its effective tablespace.
    fn place_relation(&mut self, _member: DependencyIdentity, _tablespace: TablespaceId) {}

    /// Apply a validated PostgreSQL tablespace statement.
    fn apply_tablespace(self, statement: &TablespaceChange) -> Result<Self, AnalysisError>;
}
