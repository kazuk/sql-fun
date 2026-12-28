//! Installed procedural languages.
use crate::{context::ParseContext, names::FullName, sem::LanguageDefinition};

/// An installed PostgreSQL procedural language.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Language {
    name: FullName,
    trusted: bool,
    handler: Vec<String>,
    inline: Option<Vec<String>>,
    validator: Option<Vec<String>>,
}

impl Language {
    pub(crate) fn from_definition(
        definition: &LanguageDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            name: definition.name().clone(),
            trusted: definition.is_trusted(),
            handler: definition.handler().to_vec(),
            inline: definition.inline().map(<[String]>::to_vec),
            validator: definition.validator().map(<[String]>::to_vec),
        }
    }

    /// Database-wide language name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Whether the language was declared TRUSTED.
    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Written call handler components.
    #[must_use]
    pub fn handler(&self) -> &[String] {
        &self.handler
    }

    /// Written inline handler components, when declared.
    #[must_use]
    pub fn inline(&self) -> Option<&[String]> {
        self.inline.as_deref()
    }

    /// Written validator components, when declared.
    #[must_use]
    pub fn validator(&self) -> Option<&[String]> {
        self.validator.as_deref()
    }

    pub(crate) fn callback_dependencies(&self) -> impl Iterator<Item = &[String]> {
        std::iter::once(self.handler())
            .chain(self.inline())
            .chain(self.validator())
    }
}
