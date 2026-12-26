//! Installed procedural languages.
use crate::{
    context::ParseContext,
    names::FullName,
    sem::{LanguageDefinition, OwnershipIdentity},
};

/// An installed PostgreSQL procedural language.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Language {
    definition: LanguageDefinition,
}

impl Language {
    pub(crate) fn from_definition(
        definition: &LanguageDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            definition: definition.clone(),
        }
    }

    /// Database-wide language name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.definition.name()
    }

    /// Whether the language was declared TRUSTED.
    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        self.definition.is_trusted()
    }

    /// The exact call handler.
    #[must_use]
    pub const fn handler(&self) -> &OwnershipIdentity {
        self.definition.handler()
    }

    /// The exact inline handler, when declared.
    #[must_use]
    pub const fn inline(&self) -> Option<&OwnershipIdentity> {
        self.definition.inline()
    }

    /// The exact validator, when declared.
    #[must_use]
    pub const fn validator(&self) -> Option<&OwnershipIdentity> {
        self.definition.validator()
    }

    pub(crate) fn routine_dependencies(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        self.definition.routine_dependencies()
    }
}
