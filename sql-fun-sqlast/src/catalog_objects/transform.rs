//! Installed PostgreSQL transforms.

use crate::{
    context::ParseContext,
    sem::{TransformDefinition, TransformIdentity, TransformRoutine},
};

/// An installed PostgreSQL transform for a data type and language.
#[derive(Clone, Debug)]
pub struct Transform(TransformDefinition);

impl Transform {
    pub(crate) fn from_definition(
        definition: &TransformDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    /// Compound identity of this transform.
    #[must_use]
    pub const fn identity(&self) -> &TransformIdentity {
        self.0.identity()
    }

    /// Routine reference for converting a SQL datum to a language value.
    #[must_use]
    pub const fn from_sql(&self) -> Option<&TransformRoutine> {
        self.0.from_sql()
    }

    /// Routine reference for converting a language value to a SQL datum.
    #[must_use]
    pub const fn to_sql(&self) -> Option<&TransformRoutine> {
        self.0.to_sql()
    }
}
