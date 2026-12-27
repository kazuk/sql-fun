//! Installed PostgreSQL text search parsers.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{OwnershipIdentity, TextSearchParserDefinition},
};

/// A text search parser installed in the catalog.
#[derive(Clone, Debug)]
pub struct TextSearchParser(TextSearchParserDefinition);

impl TextSearchParser {
    pub(crate) fn from_definition(
        definition: &TextSearchParserDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    /// Qualified parser name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }

    /// Exact callback identities, in declaration-role order.
    pub fn callbacks(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        self.0.callbacks()
    }
}
