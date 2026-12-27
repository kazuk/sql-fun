//! Retained SQL declaration data for installed extensions.

use crate::{context::ParseContext, sem::CreateExtension};

/// Catalog representation of an installed extension's retained declaration.
#[derive(Debug, Clone)]
pub struct Extension(CreateExtension);

impl Extension {
    pub(crate) fn from_create_extension(
        declaration: &CreateExtension,
        _context: &impl ParseContext,
    ) -> Self {
        Self(declaration.clone())
    }

    /// Database-wide extension name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Explicit schema in the declaration.
    #[must_use]
    pub fn schema(&self) -> Option<&str> {
        self.0.schema()
    }

    /// Whether the declaration specified `IF NOT EXISTS`.
    #[must_use]
    pub const fn if_not_exists(&self) -> bool {
        self.0.if_not_exists()
    }
}
