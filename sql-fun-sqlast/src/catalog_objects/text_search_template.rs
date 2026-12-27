//! Installed PostgreSQL text search templates.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{OwnershipIdentity, TextSearchTemplateDefinition},
};

/// A text search template installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchTemplate(TextSearchTemplateDefinition);

impl TextSearchTemplate {
    pub(crate) fn from_definition(
        definition: &TextSearchTemplateDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    /// Qualified template name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }

    /// Qualified initializer name, if specified.
    #[must_use]
    pub const fn init(&self) -> Option<&FullName> {
        self.0.init()
    }

    /// Qualified lexizer name.
    #[must_use]
    pub const fn lexize(&self) -> &FullName {
        self.0.lexize()
    }

    /// Exact callback identities, in initializer then lexizer order.
    pub(crate) fn callbacks(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        self.0.callbacks()
    }
}
