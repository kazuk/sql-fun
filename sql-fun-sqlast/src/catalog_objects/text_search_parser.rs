//! Installed PostgreSQL text search parsers.

use std::collections::BTreeMap;

use crate::{
    context::{ParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{TextSearchParserCallbackKind, TextSearchParserDefinition, TextSearchParserId},
};

/// A text search parser installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchParser {
    id: TextSearchParserId,
    name: FullName,
    protected: bool,
    callbacks: BTreeMap<TextSearchParserCallbackKind, Vec<String>>,
}

impl TextSearchParser {
    pub(crate) fn from_definition(
        definition: &TextSearchParserDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: TextSearchParserId::allocate(),
            name: definition.name().clone(),
            protected: false,
            callbacks: definition.callback_bindings().clone(),
        }
    }

    /// Identity of this creation across catalog layers and schema renames.
    pub const fn id(&self) -> TextSearchParserId {
        self.id
    }

    pub(crate) fn set_catalog_name(&mut self, name: &FullName) {
        self.name = name.clone();
    }

    pub(crate) const fn protect_snapshot(&mut self, builtin: bool) {
        self.protected = builtin;
    }

    pub(crate) const fn is_protected(&self) -> bool {
        self.protected
    }

    /// Qualified parser name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    pub(crate) fn callback_dependencies(&self) -> impl Iterator<Item = DependencyIdentity> {
        self.callbacks
            .values()
            .map(|callback| DependencyIdentity::opaque(callback))
    }
}
