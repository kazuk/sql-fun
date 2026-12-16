use crate::{
    names::FullName,
    sem::{TextSearchConfigurationDefinition, TextSearchConfigurationId},
};

/// Reads from the effective text search configuration catalog.
pub trait TextSearchConfigurationInfoRead {
    /// Resolve a publication only while it remains visible.
    fn text_search_configuration_by_id(
        &self,
        _id: TextSearchConfigurationId,
    ) -> Option<&TextSearchConfigurationDefinition> {
        None
    }

    /// Look up a text search configuration by its qualified name.
    fn text_search_configuration(
        &self,
        _name: &FullName,
    ) -> Option<&TextSearchConfigurationDefinition> {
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
        definition: &TextSearchConfigurationDefinition,
    ) -> Self;
}
