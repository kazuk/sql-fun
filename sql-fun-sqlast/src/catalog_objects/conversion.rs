//! Installed encoding conversions and their catalog-facing metadata.

use crate::{
    context::ParseContext,
    names::FullName,
    sem::{ConversionDefinition, ConversionId, DefaultConversionKey, EncodingPair},
};

/// An installed PostgreSQL encoding conversion.
#[derive(Clone, Debug)]
pub struct Conversion {
    id: ConversionId,
    name: FullName,
    encodings: EncodingPair,
    callback: Vec<String>,
    default: bool,
}

impl Conversion {
    pub(crate) fn from_definition(
        definition: &ConversionDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: ConversionId::allocate(),
            name: definition.name().clone(),
            encodings: definition.encodings(),
            callback: definition.callback().to_vec(),
            default: definition.is_default(),
        }
    }

    /// Stable identity of this conversion.
    #[must_use]
    pub const fn id(&self) -> ConversionId {
        self.id
    }

    pub(crate) fn set_catalog_name(&mut self, name: FullName) {
        self.name = name;
    }

    /// Qualified conversion name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Canonical source and destination encodings, in that order.
    #[must_use]
    pub const fn encodings(&self) -> EncodingPair {
        self.encodings
    }

    /// Callback identifier components as written.
    #[must_use]
    pub fn callback(&self) -> &[String] {
        &self.callback
    }

    /// Whether this conversion occupies its schema's default slot.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.default
    }

    pub(crate) fn default_key(&self) -> Option<DefaultConversionKey> {
        if self.is_default() {
            Some(DefaultConversionKey::new(
                self.name.schema().expect("qualified conversion"),
                self.encodings,
            ))
        } else {
            None
        }
    }
}
