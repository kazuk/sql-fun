use crate::{
    catalog_objects::Conversion,
    context::{DeletedCatalogBinding, FrozenCatalogAccess},
    names::FullName,
    sem::{ConversionDefinition, ConversionId, DefaultConversionKey},
};

/// Reads from the effective encoding conversion catalog.
pub trait ConversionInfoRead {
    #[doc(hidden)]
    fn frozen_conversion_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&Conversion>;

    #[doc(hidden)]
    fn frozen_deleted_conversion_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, Conversion>>;

    #[doc(hidden)]
    fn frozen_conversion_key(
        &self,
        access: FrozenCatalogAccess,
        id: ConversionId,
    ) -> Option<&FullName>;

    /// Look up a conversion by its exact qualified name.
    fn conversion(&self, _name: &FullName) -> Option<&Conversion>;

    /// Look up the effective conversion for a stable identity.
    fn conversion_by_id(&self, id: ConversionId) -> Option<&Conversion>;

    /// Find the default conversion for a canonical encoding pair in one schema.
    fn default_conversion(&self, _key: &DefaultConversionKey) -> Option<&FullName>;
}

/// Publishes conversion declarations to a mutable schema layer.
pub trait ConversionInfoWrite: Sized {
    /// Publish a previously validated definition.
    fn register_conversion(self, _definition: &ConversionDefinition) -> Self {
        self
    }
}
