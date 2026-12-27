//! Installed PostgreSQL text search configurations.

use crate::{
    context::ParseContext,
    sem::{MappingState, TextSearchConfigurationDefinition, TextSearchConfigurationId},
};

/// A text search configuration installed under a separate catalog key.
#[derive(Clone, Debug)]
pub struct TextSearchConfiguration(TextSearchConfigurationDefinition);

impl TextSearchConfiguration {
    pub(crate) fn from_definition(
        definition: &TextSearchConfigurationDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    /// Identity of this creation across catalog layers and key changes.
    #[must_use]
    pub const fn id(&self) -> TextSearchConfigurationId {
        self.0.id()
    }

    /// Ordered dictionary bindings retained for subsequent schema statements.
    #[must_use]
    pub const fn mappings(&self) -> &MappingState {
        self.0.mappings()
    }

    pub(crate) const fn is_protected(&self) -> bool {
        self.0.is_protected()
    }

    pub(crate) const fn with_mappings(
        &self,
        mappings: MappingState,
    ) -> TextSearchConfigurationDefinition {
        self.0.with_mappings(mappings)
    }
}
