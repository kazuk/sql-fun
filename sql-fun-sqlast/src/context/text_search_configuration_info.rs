use crate::{
    catalog_objects::TextSearchConfiguration,
    names::FullName,
    sem::{TextSearchConfigurationDefinition, TextSearchConfigurationId},
};

/// Reads from the effective text search configuration catalog.
pub trait TextSearchConfigurationInfoRead {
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
    ) -> Option<(&FullName, &TextSearchConfiguration)> {
        None
    }

    /// Look up a text search configuration by its qualified name.
    fn text_search_configuration(&self, _name: &FullName) -> Option<&TextSearchConfiguration> {
        None
    }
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
