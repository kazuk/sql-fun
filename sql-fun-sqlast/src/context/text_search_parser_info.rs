use crate::{
    catalog_objects::TextSearchParser,
    names::FullName,
    sem::{TextSearchParserDefinition, TextSearchParserId},
};

/// Reads from the effective text search parser catalog.
pub trait TextSearchParserInfoRead {
    /// Look up a text search parser by its qualified name.
    fn text_search_parser(&self, name: &FullName) -> Option<&TextSearchParser>;

    /// Look up the effective parser for a catalog identity.
    fn text_search_parser_by_id(&self, id: TextSearchParserId) -> Option<&TextSearchParser>;
}

/// Writes to a mutable schema layer.
pub trait TextSearchParserInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_parser(self, definition: &TextSearchParserDefinition) -> Self;
}
