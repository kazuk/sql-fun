use crate::context::{DeletedCatalogBinding, FrozenCatalogAccess};
use std::collections::HashMap;

use crate::{
    catalog_objects::Conversion,
    context::{
        ConversionInfoRead, FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError,
        },
    },
    names::{FullName, SchemaName},
    sem::{ConversionId, DefaultConversionKey, SourcePathWithSpan},
};

impl Definition<FullName> for Conversion {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        ConversionInfoRead::frozen_conversion_binding(base, FrozenCatalogAccess(()), key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        ConversionInfoRead::frozen_deleted_conversion_binding(base, FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<FullName> for Conversion {
    type Id = ConversionId;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        ConversionInfoRead::frozen_conversion_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ConversionCatalog {
    definitions: LayeredCatalogMap<FullName, Conversion>,
    defaults: HashMap<DefaultConversionKey, Option<FullName>>,
}

impl ConversionCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            definitions: LayeredCatalogMap::new(base),
            defaults: HashMap::new(),
        }
    }

    pub(in crate::context) fn get(&self, name: &FullName) -> Option<&Conversion> {
        self.definitions.get(name)
    }

    pub(in crate::context) fn by_id(&self, id: ConversionId) -> Option<&Conversion> {
        Some(self.definitions.by_id(id)?.1)
    }

    #[cfg(not(test))]
    pub(crate) fn visit_local(&self, visit: &mut dyn FnMut(&FullName)) {
        for name in self.definitions.keys.values() {
            visit(name);
        }
    }

    pub(in crate::context) fn default_name(&self, key: &DefaultConversionKey) -> Option<&FullName> {
        match self.defaults.get(key) {
            Some(local) => local.as_ref(),
            None => self.definitions.base.as_ref()?.default_conversion(key),
        }
    }

    pub(in crate::context) fn insert(&mut self, definition: &Conversion) {
        self.definitions
            .insert(definition.name(), definition.clone());
        if let Some(key) = definition.default_key() {
            self.defaults.insert(key, Some(definition.name().clone()));
        }
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: ConversionId,
        source: Option<&SourcePathWithSpan>,
    ) {
        let Some((_, definition)) = self.definitions.by_id(id) else {
            return;
        };
        let key = definition.default_key();
        self.definitions.remove_by_id(id, source.cloned());
        if let Some(key) = key {
            self.defaults.insert(key, None);
        }
    }

    #[cfg(test)]
    pub(in crate::context) fn deleted(&self, name: &FullName) -> Option<&Conversion> {
        Some(self.definitions.deleted(name)?.0)
    }

    pub(in crate::context) fn rename(
        &mut self,
        id: ConversionId,
        schema: &SchemaName,
    ) -> Result<(), RekeyError> {
        let mut definition = self.by_id(id).ok_or(RekeyError::MissingSource)?.clone();
        let previous_default = definition.default_key();
        let name = definition.name().replace_schema(schema);
        self.definitions.rekey(definition.name(), &name)?;
        definition.set_catalog_name(name);
        if let Some(key) = previous_default {
            self.defaults.insert(key, None);
        }
        self.insert(&definition);
        Ok(())
    }
}

impl ConversionCatalog {
    pub(crate) fn frozen_conversion_binding(&self, key: &FullName) -> Option<&Conversion> {
        self.definitions.get(key)
    }

    pub(crate) fn frozen_deleted_conversion_binding(
        &self,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, Conversion>> {
        self.definitions.deleted(key)
    }

    pub(crate) fn frozen_conversion_key(&self, id: ConversionId) -> Option<&FullName> {
        self.definitions.by_id(id).map(|(key, _)| key)
    }
}
