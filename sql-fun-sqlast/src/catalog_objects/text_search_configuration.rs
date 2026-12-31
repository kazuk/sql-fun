//! Installed PostgreSQL text search configurations.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{
        MappingState, TextSearchConfigurationDefinition, TextSearchConfigurationId,
        TextSearchParserId,
    },
};

/// A text search configuration installed under a separate catalog key.
#[derive(Clone, Debug)]
pub struct TextSearchConfiguration {
    id: TextSearchConfigurationId,
    protected: bool,
    parser: TextSearchParserId,
    mappings: MappingState,
}

impl TextSearchConfiguration {
    pub(crate) fn from_definition(
        definition: &TextSearchConfigurationDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: definition.id(),
            protected: false,
            parser: definition.parser(),
            mappings: definition.mappings().clone(),
        }
    }

    /// Identity of this creation across catalog layers and key changes.
    #[must_use]
    pub const fn id(&self) -> TextSearchConfigurationId {
        self.id
    }

    /// Parser used by the configuration.
    pub const fn parser(&self) -> TextSearchParserId {
        self.parser
    }

    /// Ordered dictionary bindings retained for subsequent schema statements.
    #[must_use]
    pub const fn mappings(&self) -> &MappingState {
        &self.mappings
    }

    pub(crate) const fn is_protected(&self) -> bool {
        self.protected
    }

    pub(crate) fn protect_snapshot(&mut self, name: &FullName, builtin: bool) {
        self.protected = builtin && *name == FullName::with_schema("pg_catalog", "simple");
    }

    pub(crate) fn updated_from_definition(
        &self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let mut updated = self.clone();
        updated.mappings = definition.mappings().clone();
        updated
    }

    pub(crate) const fn with_mappings(
        &self,
        mappings: MappingState,
    ) -> TextSearchConfigurationDefinition {
        TextSearchConfigurationDefinition::with_mappings(self.id, mappings, self.parser)
    }
}
