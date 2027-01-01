use crate::{
    catalog_objects::TextSearchDictionary,
    context::{
        DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess,
        TextSearchDictionaryInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError,
        },
    },
    names::FullName,
    sem::{SourcePathWithSpan, TextSearchDictionaryId},
};

impl Definition<FullName> for TextSearchDictionary {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        TextSearchDictionaryInfoRead::frozen_dictionary_binding(base, FrozenCatalogAccess(()), key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        TextSearchDictionaryInfoRead::frozen_deleted_dictionary_binding(
            base,
            FrozenCatalogAccess(()),
            key,
        )
    }
}

impl IdentifiedDefinition<FullName> for TextSearchDictionary {
    type Id = TextSearchDictionaryId;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        TextSearchDictionaryInfoRead::frozen_dictionary_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DictionaryCatalog(LayeredCatalogMap<FullName, TextSearchDictionary>);

impl DictionaryCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(crate) fn get(&self, name: &FullName) -> Option<&TextSearchDictionary> {
        self.0.get(name)
    }

    pub(crate) fn by_id(&self, id: TextSearchDictionaryId) -> Option<&TextSearchDictionary> {
        Some(self.0.by_id(id)?.1)
    }

    pub(crate) fn insert(&mut self, definition: &TextSearchDictionary) {
        self.0.insert(definition.name(), definition.clone());
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: TextSearchDictionaryId,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.0.remove_by_id(id, source.cloned());
    }

    pub(in crate::context) fn rename(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<(), RekeyError> {
        let mut definition = self.get(old).ok_or(RekeyError::MissingSource)?.clone();
        self.0.rekey(old, new)?;
        definition.set_catalog_name(new.clone());
        self.insert(&definition);
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::context) fn deleted(
        &self,
        name: &FullName,
    ) -> Option<(&TextSearchDictionary, &Option<SourcePathWithSpan>)> {
        self.0.deleted(name)
    }

    #[cfg(not(test))]
    pub(crate) fn visit_local(&self, visit: &mut dyn FnMut(&TextSearchDictionary)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(definition) = slot.live() {
                visit(definition);
            }
        }
    }
}

impl DictionaryCatalog {
    pub(crate) fn frozen_dictionary_binding(
        &self,
        key: &FullName,
    ) -> Option<&TextSearchDictionary> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_dictionary_binding(
        &self,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchDictionary>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_dictionary_key(&self, id: TextSearchDictionaryId) -> Option<&FullName> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
