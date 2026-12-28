//! Installed PostgreSQL transforms.

use crate::{
    context::ParseContext,
    sem::{TransformDefinition, TransformIdentity, TransformRoutine},
};

/// An installed PostgreSQL transform for a data type and language.
#[derive(Clone, Debug)]
pub struct Transform {
    identity: TransformIdentity,
    from_sql: Option<TransformRoutine>,
    to_sql: Option<TransformRoutine>,
}

impl Transform {
    pub(crate) fn from_definition(
        definition: &TransformDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            identity: definition.identity().clone(),
            from_sql: definition.from_sql().cloned(),
            to_sql: definition.to_sql().cloned(),
        }
    }

    /// Compound identity of this transform.
    #[must_use]
    pub const fn identity(&self) -> &TransformIdentity {
        &self.identity
    }

    /// Routine reference for converting a SQL datum to a language value.
    #[must_use]
    pub const fn from_sql(&self) -> Option<&TransformRoutine> {
        self.from_sql.as_ref()
    }

    /// Routine reference for converting a language value to a SQL datum.
    #[must_use]
    pub const fn to_sql(&self) -> Option<&TransformRoutine> {
        self.to_sql.as_ref()
    }
}
