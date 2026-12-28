//! Installed PostgreSQL text search dictionaries.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{TextSearchDictionaryDefinition, TextSearchDictionaryId, TextSearchTemplateId},
};

/// A text search dictionary installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchDictionary {
    id: TextSearchDictionaryId,
    name: FullName,
    template_id: TextSearchTemplateId,
}

impl TextSearchDictionary {
    pub(crate) fn from_definition(
        definition: &TextSearchDictionaryDefinition,
        context: &impl ParseContext,
    ) -> Self {
        context
            .text_search_template_by_id(definition.template_id())
            .expect("missing text search template for dictionary");
        Self {
            id: definition.id(),
            name: definition.name().clone(),
            template_id: definition.template_id(),
        }
    }

    /// Identity of this creation across catalog layers and schema renames.
    #[must_use]
    pub const fn id(&self) -> TextSearchDictionaryId {
        self.id
    }

    /// Current qualified dictionary name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Identity of the resolved template creation.
    #[must_use]
    pub const fn template_id(&self) -> TextSearchTemplateId {
        self.template_id
    }

    pub(crate) fn set_catalog_name(&mut self, name: FullName) {
        self.name = name;
    }
}
