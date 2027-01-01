use crate::{
    catalog_objects::TextSearchDictionary,
    context::{DeletedCatalogBinding, FrozenCatalogAccess},
    names::FullName,
    sem::{TextSearchDictionaryDefinition, TextSearchDictionaryId},
};

/// Reads from the effective text search dictionary catalog.
pub trait TextSearchDictionaryInfoRead {
    #[doc(hidden)]
    fn frozen_visit_local_text_search_dictionaries(
        &self,
        access: FrozenCatalogAccess,
        visit: &mut dyn FnMut(&TextSearchDictionary),
    );

    #[doc(hidden)]
    fn frozen_dictionary_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&TextSearchDictionary>;

    #[doc(hidden)]
    fn frozen_deleted_dictionary_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchDictionary>>;

    #[doc(hidden)]
    fn frozen_dictionary_key(
        &self,
        access: FrozenCatalogAccess,
        id: TextSearchDictionaryId,
    ) -> Option<&FullName>;

    /// Resolve a live dictionary by its creation identity.
    fn text_search_dictionary_by_id(
        &self,
        _id: TextSearchDictionaryId,
    ) -> Option<&TextSearchDictionary>;

    /// Look up a text search dictionary by its qualified name.
    fn text_search_dictionary(&self, _name: &FullName) -> Option<&TextSearchDictionary>;
}

/// Writes to a mutable schema layer.
pub trait TextSearchDictionaryInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_text_search_dictionary(self, definition: &TextSearchDictionaryDefinition) -> Self;
}
