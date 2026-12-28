//! Installed PostgreSQL text search parsers.

use std::collections::BTreeMap;

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{
        OwnershipIdentity, TextSearchParserCallbackKind, TextSearchParserDefinition,
        TextSearchParserId,
    },
};

/// A text search parser installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchParser {
    id: TextSearchParserId,
    name: FullName,
    callbacks: BTreeMap<TextSearchParserCallbackKind, OwnershipIdentity>,
}

impl TextSearchParser {
    pub(crate) fn from_definition(
        definition: &TextSearchParserDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: TextSearchParserId::allocate(),
            name: definition.name().clone(),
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

    /// Qualified parser name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Exact callback identities, in declaration-role order.
    pub fn callbacks(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        self.callbacks.values()
    }
}
