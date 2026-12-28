//! Retained declaration presence for installed extensions.

use crate::{context::ParseContext, sem::CreateExtension};

/// Catalog representation of an installed extension's retained declaration.
#[derive(Debug, Clone)]
pub struct Extension {}

impl Extension {
    pub(crate) const fn from_create_extension(
        _declaration: &CreateExtension,
        _context: &impl ParseContext,
    ) -> Self {
        Self {}
    }
}
