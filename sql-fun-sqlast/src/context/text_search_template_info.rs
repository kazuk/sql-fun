use crate::{
    catalog_objects::TextSearchTemplate,
    names::FullName,
    sem::{SourcePathWithSpan, TextSearchTemplateDefinition, TextSearchTemplateId},
};

/// A dropped template definition and its retained removal provenance.
#[derive(Clone, Copy, Debug)]
pub struct TextSearchTemplateDeletion<'a> {
    definition: &'a TextSearchTemplate,
    source: &'a Option<SourcePathWithSpan>,
}

impl<'a> TextSearchTemplateDeletion<'a> {
    /// Borrow the dropped definition and its removal provenance.
    pub const fn new(
        definition: &'a TextSearchTemplate,
        source: &'a Option<SourcePathWithSpan>,
    ) -> Self {
        Self { definition, source }
    }

    /// The definition retained when the template was removed.
    pub const fn definition(&self) -> &'a TextSearchTemplate {
        self.definition
    }

    /// The source location of the removal, when available.
    pub const fn source(&self) -> &'a Option<SourcePathWithSpan> {
        self.source
    }
}

/// Reads from the effective text search template catalog.
pub trait TextSearchTemplateInfoRead {
    /// Look up a text search template by its qualified name.
    fn text_search_template(&self, name: &FullName) -> Option<&TextSearchTemplate>;

    /// Look up the effective template for a catalog identity.
    fn text_search_template_by_id(&self, id: TextSearchTemplateId) -> Option<&TextSearchTemplate>;

    /// Look up the retained definition and removal source for a dropped binding.
    fn deleted_text_search_template(
        &self,
        name: &FullName,
    ) -> Option<TextSearchTemplateDeletion<'_>>;
}

/// Writes to a mutable schema layer.
pub trait TextSearchTemplateInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_template(self, definition: &TextSearchTemplateDefinition) -> Self;
}
