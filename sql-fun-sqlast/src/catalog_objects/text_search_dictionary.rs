//! Installed PostgreSQL text search dictionaries.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{TextSearchDictionaryDefinition, TextSearchDictionaryId, TextSearchTemplateId},
};

/// A text search dictionary installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchDictionary(TextSearchDictionaryDefinition);

impl TextSearchDictionary {
    pub(crate) fn from_definition(
        definition: &TextSearchDictionaryDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    /// Identity of this creation across catalog layers and schema renames.
    #[must_use]
    pub const fn id(&self) -> TextSearchDictionaryId {
        self.0.id()
    }

    /// Current qualified dictionary name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }

    /// Identity of the resolved template creation.
    #[must_use]
    pub const fn template_id(&self) -> TextSearchTemplateId {
        self.0.template_id()
    }

    /// Qualified template name captured when the declaration was analyzed.
    #[must_use]
    pub const fn template(&self) -> &FullName {
        self.0.template()
    }

    pub(crate) fn set_catalog_name(&mut self, name: FullName) {
        self.0.set_catalog_name(name);
    }
}
