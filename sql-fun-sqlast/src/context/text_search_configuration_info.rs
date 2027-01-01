use crate::{
    catalog_objects::TextSearchConfiguration,
    context::{DeletedCatalogBinding, FrozenCatalogAccess},
    names::FullName,
    sem::{TextSearchConfigurationDefinition, TextSearchConfigurationId},
};

/// Reads from the effective text search configuration catalog.
pub trait TextSearchConfigurationInfoRead {
    #[doc(hidden)]
    fn frozen_configuration_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&TextSearchConfiguration>;

    #[doc(hidden)]
    fn frozen_deleted_configuration_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchConfiguration>>;

    #[doc(hidden)]
    fn frozen_configuration_key(
        &self,
        access: FrozenCatalogAccess,
        id: TextSearchConfigurationId,
    ) -> Option<&FullName>;

    /// Resolve a publication only while it remains visible.
    fn text_search_configuration_by_id(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<&TextSearchConfiguration> {
        Some(self.text_search_configuration_binding(id)?.1)
    }

    /// Resolve a visible publication together with its current qualified name.
    fn text_search_configuration_binding(
        &self,
        _id: TextSearchConfigurationId,
    ) -> Option<(&FullName, &TextSearchConfiguration)>;

    /// Look up a text search configuration by its qualified name.
    fn text_search_configuration(&self, _name: &FullName) -> Option<&TextSearchConfiguration>;
}

/// Writes to a mutable schema layer.
pub trait TextSearchConfigurationInfoWrite: Sized {
    /// Update an existing publication without changing extension ownership.
    fn update_text_search_configuration(
        self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self;

    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_configuration(
        self,
        name: &FullName,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self;
}
