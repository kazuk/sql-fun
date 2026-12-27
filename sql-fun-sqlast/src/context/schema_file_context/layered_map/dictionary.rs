use crate::{
    catalog_objects::TextSearchDictionary,
    context::{
        FrozenBaseContext,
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
        base.dictionaries()?.get(key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.dictionaries()?.0.deleted(key)
    }
}

impl IdentifiedDefinition<FullName> for TextSearchDictionary {
    type Id = TextSearchDictionaryId;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        Some(base.dictionaries()?.0.by_id(id)?.0)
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
        if let Some((key, definition)) = self.0.by_id(id) {
            self.0
                .remove(&key.clone(), definition.clone(), source.cloned());
        }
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
    pub(in crate::context) fn visit_local(&self, visit: &mut dyn FnMut(&TextSearchDictionary)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(definition) = slot.live() {
                visit(definition);
            }
        }
    }
}
