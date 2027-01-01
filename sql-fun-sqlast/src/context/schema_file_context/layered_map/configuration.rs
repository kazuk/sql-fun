//! Store configuration identities independently of their current qualified names.

use crate::{
    catalog_objects::TextSearchConfiguration,
    context::{
        DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess,
        TextSearchConfigurationInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError,
        },
    },
    names::FullName,
    sem::{SourcePathWithSpan, TextSearchConfigurationId},
};

impl Definition<FullName> for TextSearchConfiguration {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        TextSearchConfigurationInfoRead::frozen_configuration_binding(
            base,
            FrozenCatalogAccess(()),
            key,
        )
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        TextSearchConfigurationInfoRead::frozen_deleted_configuration_binding(
            base,
            FrozenCatalogAccess(()),
            key,
        )
    }
}

impl IdentifiedDefinition<FullName> for TextSearchConfiguration {
    type Id = TextSearchConfigurationId;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        TextSearchConfigurationInfoRead::frozen_configuration_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ConfigurationCatalog(LayeredCatalogMap<FullName, TextSearchConfiguration>);

impl ConfigurationCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(crate) fn get(&self, name: &FullName) -> Option<&TextSearchConfiguration> {
        self.0.get(name)
    }

    pub(crate) fn by_id(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<(&FullName, &TextSearchConfiguration)> {
        self.0.by_id(id)
    }

    pub(crate) fn insert(&mut self, name: &FullName, definition: TextSearchConfiguration) {
        self.0.insert(name, definition);
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: TextSearchConfigurationId,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.0.remove_by_id(id, source.cloned());
    }

    pub(in crate::context) fn rekey(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<(), RekeyError> {
        self.0.rekey(old, new)
    }

    #[cfg(not(test))]
    pub(crate) fn visit_local(&self, visit: &mut dyn FnMut(&FullName)) {
        for name in self.0.keys.values() {
            visit(name);
        }
    }

    #[cfg(test)]
    pub(in crate::context) fn deleted(
        &self,
        name: &FullName,
    ) -> Option<(&TextSearchConfiguration, &Option<SourcePathWithSpan>)> {
        self.0.deleted(name)
    }
}

impl ConfigurationCatalog {
    pub(crate) fn frozen_configuration_binding(
        &self,
        key: &FullName,
    ) -> Option<&TextSearchConfiguration> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_configuration_binding(
        &self,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchConfiguration>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_configuration_key(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<&FullName> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
