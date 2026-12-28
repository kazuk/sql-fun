//! Installed PostgreSQL text search templates.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{OwnershipIdentity, TextSearchTemplateDefinition, TextSearchTemplateId},
};

/// A text search template installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchTemplate {
    id: TextSearchTemplateId,
    name: FullName,
    init: Option<OwnershipIdentity>,
    lexize: OwnershipIdentity,
}

impl TextSearchTemplate {
    pub(crate) fn from_definition(
        definition: &TextSearchTemplateDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: TextSearchTemplateId::allocate(),
            name: definition.name().clone(),
            init: definition.init_binding().cloned(),
            lexize: definition.lexize_binding().clone(),
        }
    }

    /// Identity of this creation across catalog layers and schema renames.
    pub const fn id(&self) -> TextSearchTemplateId {
        self.id
    }

    pub(crate) fn set_catalog_name(&mut self, name: &FullName) {
        self.name = name.clone();
    }

    /// Qualified template name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Qualified initializer name, if specified.
    #[must_use]
    pub const fn init(&self) -> Option<&FullName> {
        match &self.init {
            Some(identity) => identity.legacy_name(),
            None => None,
        }
    }

    /// Qualified lexizer name.
    #[must_use]
    pub const fn lexize(&self) -> &FullName {
        self.lexize.routine_name()
    }

    /// Exact callback identities, in initializer then lexizer order.
    pub(crate) fn callbacks(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        self.init.iter().chain(std::iter::once(&self.lexize))
    }
}
