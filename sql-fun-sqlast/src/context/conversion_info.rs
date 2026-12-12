use crate::{
    names::{FullName, SchemaName},
    sem::ConversionDefinition,
};

/// Reads from the effective encoding conversion catalog.
pub trait ConversionInfoRead {
    /// Look up a conversion by its exact qualified name.
    fn conversion(&self, _name: &FullName) -> Option<&ConversionDefinition> {
        None
    }

    /// Find the default conversion for a canonical encoding pair in one schema.
    fn default_conversion(
        &self,
        _schema: &SchemaName,
        _encodings: (&'static str, &'static str),
    ) -> Option<&FullName> {
        None
    }
}

/// Publishes conversion declarations to a mutable schema layer.
pub trait ConversionInfoWrite: Sized {
    /// Publish a previously validated definition.
    fn register_conversion(self, _definition: &ConversionDefinition) -> Self {
        self
    }
}
