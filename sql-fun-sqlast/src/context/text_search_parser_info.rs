use crate::{
    catalog_objects::TextSearchParser,
    names::FullName,
    sem::{SourcePathWithSpan, TextSearchParserDefinition, TextSearchParserId},
};

/// A dropped parser definition and its retained removal provenance.
#[derive(Clone, Copy, Debug)]
pub struct TextSearchParserDeletion<'a> {
    definition: &'a TextSearchParser,
    source: &'a Option<SourcePathWithSpan>,
}

impl<'a> TextSearchParserDeletion<'a> {
    /// Borrow the dropped definition and its removal provenance.
    pub const fn new(
        definition: &'a TextSearchParser,
        source: &'a Option<SourcePathWithSpan>,
    ) -> Self {
        Self { definition, source }
    }

    /// The definition retained when the parser was removed.
    pub const fn definition(&self) -> &'a TextSearchParser {
        self.definition
    }

    /// The source location of the removal, when available.
    pub const fn source(&self) -> &'a Option<SourcePathWithSpan> {
        self.source
    }
}

/// Reads from the effective text search parser catalog.
pub trait TextSearchParserInfoRead {
    /// Look up a text search parser by its qualified name.
    fn text_search_parser(&self, name: &FullName) -> Option<&TextSearchParser>;

    /// Look up the effective parser for a catalog identity.
    fn text_search_parser_by_id(&self, id: TextSearchParserId) -> Option<&TextSearchParser>;

    /// Look up the retained definition and removal source for a dropped binding.
    fn deleted_text_search_parser(&self, name: &FullName) -> Option<TextSearchParserDeletion<'_>>;
}

/// Writes to a mutable schema layer.
pub trait TextSearchParserInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_parser(self, definition: &TextSearchParserDefinition) -> Self;
}
