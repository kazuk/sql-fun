use crate::{names::FullName, sem::TextSearchConfigurationDefinition};

/// Reads from the effective text search configuration catalog.
pub trait TextSearchConfigurationInfoRead {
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
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_configuration(
        self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self;
}
