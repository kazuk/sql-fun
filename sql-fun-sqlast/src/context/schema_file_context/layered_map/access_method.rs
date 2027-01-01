use crate::{
    catalog_objects::AccessMethod,
    context::{
        AccessMethodInfoRead, DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess,
        schema_file_context::layered_map::{Definition, KeyOnly, LayeredCatalogMap},
    },
    sem::SourcePathWithSpan,
};

impl Definition<String> for AccessMethod {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.access_method(key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.frozen_deleted_access_method(FrozenCatalogAccess(()), key)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AccessMethodCatalog(LayeredCatalogMap<String, AccessMethod, KeyOnly>);

impl AccessMethodCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(in crate::context) fn get(&self, name: &str) -> Option<&AccessMethod> {
        self.0.get(&name.to_owned())
    }

    pub(in crate::context) fn can_exclude(&self, name: &str) -> Option<bool> {
        let inherited = || self.0.base.as_ref()?.access_method_can_exclude(name);
        self.0
            .get_with(
                &name.to_owned(),
                |method| {
                    if method.is_builtin() {
                        inherited()
                    } else {
                        None
                    }
                },
                |base, key| Some(base.access_method_can_exclude(key)),
            )
            .flatten()
    }

    pub(in crate::context) fn insert(&mut self, method: AccessMethod) {
        self.0.insert_keyed(&method.name().to_owned(), method);
    }

    pub(in crate::context) fn remove(&mut self, name: &str, source: Option<&SourcePathWithSpan>) {
        self.0.remove_keyed(&name.to_owned(), source.cloned());
    }

    #[cfg(not(test))]
    pub(crate) fn visit_local(&self, visit: &mut dyn FnMut(&AccessMethod)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(method) = slot.live() {
                visit(method);
            }
        }
    }

    #[cfg(test)]
    pub(in crate::context) fn deleted(
        &self,
        name: &str,
    ) -> Option<(&AccessMethod, &Option<SourcePathWithSpan>)> {
        self.0.deleted(&name.to_owned())
    }
}

impl AccessMethodCatalog {
    pub(crate) fn frozen_deleted_access_method(
        &self,
        name: &String,
    ) -> Option<DeletedCatalogBinding<'_, AccessMethod>> {
        self.0.deleted(name)
    }
}
