//! Installed encoding conversions and their catalog-facing metadata.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{ConversionDefinition, ConversionId, DefaultConversionKey, EncodingPair},
};

/// An installed PostgreSQL encoding conversion.
#[derive(Clone, Debug)]
pub struct Conversion(ConversionDefinition);

impl Conversion {
    pub(crate) fn from_definition(
        definition: &ConversionDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    /// Stable identity of this conversion.
    #[must_use]
    pub const fn id(&self) -> ConversionId {
        self.0.id()
    }

    pub(crate) fn set_catalog_name(&mut self, name: FullName) {
        self.0.set_catalog_name(name);
    }

    /// Qualified conversion name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }

    /// Canonical source and destination encodings, in that order.
    #[must_use]
    pub const fn encodings(&self) -> EncodingPair {
        self.0.encodings()
    }

    /// Callback identifier components as written.
    #[must_use]
    pub fn callback(&self) -> &[String] {
        self.0.callback()
    }

    /// Whether this conversion occupies its schema's default slot.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.0.is_default()
    }

    pub(crate) fn default_key(&self) -> Option<DefaultConversionKey> {
        self.0.default_key()
    }
}
