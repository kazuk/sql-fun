use crate::{
    catalog_objects::TextSearchTemplate,
    names::FullName,
    sem::{TextSearchTemplateDefinition, TextSearchTemplateId},
};

/// Reads from the effective text search template catalog.
pub trait TextSearchTemplateInfoRead {
    /// Look up a text search template by its qualified name.
    fn text_search_template(&self, name: &FullName) -> Option<&TextSearchTemplate>;

    /// Look up the effective template for a catalog identity.
    fn text_search_template_by_id(&self, id: TextSearchTemplateId) -> Option<&TextSearchTemplate>;
}

/// Writes to a mutable schema layer.
pub trait TextSearchTemplateInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_template(self, definition: &TextSearchTemplateDefinition) -> Self;
}
