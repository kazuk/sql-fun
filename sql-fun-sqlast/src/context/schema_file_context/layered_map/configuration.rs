//! Store configuration identities independently of their current qualified names.

use crate::{
    context::{
        FrozenBaseContext,
        schema_file_context::layered_map::{Definition, LayeredCatalogMap, RekeyError},
    },
    names::FullName,
    sem::{SourcePathWithSpan, TextSearchConfigurationDefinition, TextSearchConfigurationId},
};

impl Definition<FullName> for TextSearchConfigurationDefinition {
    type Id = TextSearchConfigurationId;
    type Deletion = Option<SourcePathWithSpan>;

    fn identity(&self) -> Self::Id {
        self.id()
    }

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.configurations()?.get(key)
    }

    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        Some(base.configurations()?.by_id(id)?.0)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.configurations()?.0.deleted(key)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ConfigurationCatalog(
    LayeredCatalogMap<FullName, TextSearchConfigurationDefinition>,
);

impl ConfigurationCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(crate) fn get(&self, name: &FullName) -> Option<&TextSearchConfigurationDefinition> {
        self.0.get(name)
    }

    pub(crate) fn by_id(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<(&FullName, &TextSearchConfigurationDefinition)> {
        self.0.by_id(id)
    }

    pub(crate) fn insert(
        &mut self,
        name: &FullName,
        definition: TextSearchConfigurationDefinition,
    ) {
        self.0.insert(name, definition);
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: TextSearchConfigurationId,
        source: Option<&SourcePathWithSpan>,
    ) {
        if let Some((key, definition)) = self.by_id(id) {
            self.0
                .remove(&key.clone(), definition.clone(), source.cloned());
        }
    }

    pub(in crate::context) fn rekey(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<(), RekeyError> {
        self.0.rekey(old, new)
    }

    #[cfg(not(test))]
    pub(in crate::context) fn visit_local(&self, visit: &mut dyn FnMut(&FullName)) {
        for name in self.0.keys.values() {
            visit(name);
        }
    }

    #[cfg(test)]
    pub(in crate::context) fn deleted(
        &self,
        name: &FullName,
    ) -> Option<(
        &TextSearchConfigurationDefinition,
        &Option<SourcePathWithSpan>,
    )> {
        self.0.deleted(name)
    }
}
