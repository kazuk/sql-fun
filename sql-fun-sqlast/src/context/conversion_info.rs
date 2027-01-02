use crate::{
    catalog_objects::Conversion,
    names::FullName,
    sem::{
        AnalysisError, ConversionDefinition, ConversionId, DefaultConversionKey, DropConversion,
    },
};

/// Reads from the effective encoding conversion catalog.
pub trait ConversionInfoRead {
    /// Look up a conversion by its exact qualified name.
    fn conversion(&self, _name: &FullName) -> Option<&Conversion> {
        None
    }

    /// Look up the effective conversion for a stable identity.
    fn conversion_by_id(&self, id: ConversionId) -> Option<&Conversion>;

    /// Find the default conversion for a canonical encoding pair in one schema.
    fn default_conversion(&self, _key: &DefaultConversionKey) -> Option<&FullName> {
        None
    }
}

/// Publishes conversion declarations to a mutable schema layer.
pub trait ConversionInfoWrite: Sized {
    /// Apply the resolved PostgreSQL conversion removal plan.
    fn apply_drop_conversion(self, _statement: &DropConversion) -> Result<Self, AnalysisError> {
        Ok(self)
    }

    /// Publish a previously validated definition.
    fn register_conversion(self, _definition: &ConversionDefinition) -> Self {
        self
    }
}
