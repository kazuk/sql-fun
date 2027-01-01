//! Keep language storage identity independent of name-based SQL ownership.
use crate::{
    catalog_objects::Language,
    context::{
        DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess, LanguageInfoRead,
        NamedCatalogKind,
        schema_file_context::{
            SchemaCatalog,
            layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap},
        },
    },
    names::FullName,
    sem::SourcePathWithSpan,
};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug)]
pub struct LanguageBinding {
    id: u64,
    definition: Language,
}

impl LanguageBinding {
    fn allocate_id() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("language identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return previous,
                Err(observed) => current = observed,
            }
        }
    }
}

impl Definition<FullName> for LanguageBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.language_binding(FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.deleted_language_binding(FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<FullName> for LanguageBinding {
    type Id = u64;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        base.language_binding_key(FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LanguageCatalog(LayeredCatalogMap<FullName, LanguageBinding>);

impl LanguageCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(in crate::context) fn get(&self, name: &FullName) -> Option<&Language> {
        Some(&self.0.get(name)?.definition)
    }
    pub(in crate::context) fn id(&self, name: &FullName) -> Option<u64> {
        Some(self.0.get(name)?.id)
    }
    pub(in crate::context) fn insert(&mut self, definition: &Language) {
        let name = definition.name();
        // A pinned language can exist before its first stored replacement.
        let id = self.id(name).unwrap_or_else(LanguageBinding::allocate_id);
        self.0.insert(
            name,
            LanguageBinding {
                id,
                definition: definition.clone(),
            },
        );
    }
    pub(in crate::context) fn remove(
        &mut self,
        name: &FullName,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.0.remove(name, source.cloned());
    }
    pub(in crate::context) fn list(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(binding) = slot.live() {
                visit(NamedCatalogKind::Language, binding.definition.name());
            }
        }
    }
    #[cfg(test)]
    pub(in crate::context) fn was_removed(&self, name: &FullName, id: u64) -> bool {
        self.0.by_id(id).is_none()
            && self
                .0
                .deleted(name)
                .is_some_and(|(binding, source)| binding.id == id && source.is_some())
    }
}

impl LanguageInfoRead for SchemaCatalog {
    fn language_definition(&self, name: &FullName) -> Option<&Language> {
        self.languages.get(name)
    }

    fn language_binding(
        &self,
        _access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<&LanguageBinding> {
        self.languages.0.get(name)
    }

    fn deleted_language_binding(
        &self,
        _access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, LanguageBinding>> {
        self.languages.0.deleted(name)
    }

    fn language_binding_key(&self, _access: FrozenCatalogAccess, id: u64) -> Option<&FullName> {
        self.languages.0.by_id(id).map(|(key, _)| key)
    }
}
