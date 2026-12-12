use crate::{names::FullName, sem::TextSearchParserDefinition};

/// Reads from the effective text search parser catalog.
pub trait TextSearchParserInfoRead {
    /// Look up an text search parser by its qualified name.
    fn text_search_parser(&self, _name: &FullName) -> Option<&TextSearchParserDefinition> {
        None
    }
}

/// Writes to a mutable schema layer.
pub trait TextSearchParserInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_parser(self, definition: &TextSearchParserDefinition) -> Self;
}
