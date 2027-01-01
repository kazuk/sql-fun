use crate::{
    catalog_objects::OperatorFamily,
    context::{
        DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess, OperatorFamilyInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError, Slot, field, full_name,
        },
    },
    sem::{OperatorFamilyId, OperatorFamilyKey, SourcePathWithSpan},
};

fn storage_key(key: &OperatorFamilyKey) -> String {
    let mut encoded = String::new();
    full_name(&mut encoded, key.name());
    field(&mut encoded, key.method());
    encoded
}

#[cfg(test)]
mod test_storage_key {
    use crate::{
        context::schema_file_context::layered_map::operator_family::storage_key, names::FullName,
        sem::OperatorFamilyKey,
    };

    #[test]
    fn encoding_matches_family_equality() {
        let keys = [
            FullName::from_local_name("a.b"),
            FullName::with_catalog("db", "a", "b"),
            FullName::with_schema("a", "b"),
            FullName::with_schema("a.b", "c"),
            FullName::with_schema("a", "b.c"),
            FullName::with_schema("a", "B"),
            FullName::with_schema("a", "b"),
            FullName::with_schema("a", "b\"c"),
        ]
        .into_iter()
        .flat_map(|name| {
            ["btree", "hash"].map(|method| OperatorFamilyKey::new(name.clone(), method))
        })
        .collect::<Vec<_>>();
        for left in &keys {
            for right in &keys {
                assert_eq!(storage_key(left) == storage_key(right), left == right);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct OperatorFamilyBinding {
    id: OperatorFamilyId,
    family: OperatorFamily,
}

impl Definition<String> for OperatorFamilyBinding {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        OperatorFamilyInfoRead::frozen_operator_family_binding(base, FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        OperatorFamilyInfoRead::frozen_deleted_operator_family_binding(
            base,
            FrozenCatalogAccess(()),
            key,
        )
    }
}

impl IdentifiedDefinition<String> for OperatorFamilyBinding {
    type Id = OperatorFamilyId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        OperatorFamilyInfoRead::frozen_operator_family_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub struct OperatorFamilyCatalog(LayeredCatalogMap<String, OperatorFamilyBinding>);

impl OperatorFamilyCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(in crate::context) fn get(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        Some(&self.0.get(&storage_key(key))?.family)
    }
    pub(in crate::context) fn id(&self, key: &OperatorFamilyKey) -> Option<OperatorFamilyId> {
        Some(self.0.get(&storage_key(key))?.id)
    }
    pub(in crate::context) fn by_id(&self, id: OperatorFamilyId) -> Option<&OperatorFamily> {
        Some(&self.0.by_id(id)?.1.family)
    }
    pub(in crate::context) fn local(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        Some(&self.0.slots.get(&storage_key(key))?.live()?.family)
    }
    pub(in crate::context) fn shadows(&self, key: &OperatorFamilyKey) -> bool {
        self.0.slots.get(&storage_key(key)).is_some()
    }
    pub(crate) fn visit_local(&self, mut visit: impl FnMut(&OperatorFamilyKey)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(binding) = slot.live() {
                visit(binding.family.key());
            }
        }
    }
    pub(in crate::context) fn store(&mut self, family: OperatorFamily) {
        let key = storage_key(family.key());
        let id = self
            .0
            .get(&key)
            .map_or_else(OperatorFamilyId::allocate, IdentifiedDefinition::identity);
        self.0.insert(&key, OperatorFamilyBinding { id, family });
    }
    pub(in crate::context) fn remove(
        &mut self,
        key: &OperatorFamilyKey,
        source: Option<&SourcePathWithSpan>,
    ) {
        let key = storage_key(key);
        self.0.remove(&key, source.cloned());
    }
    pub(in crate::context) fn rekey(
        &mut self,
        old: &OperatorFamilyKey,
        new: OperatorFamilyKey,
    ) -> Result<(), RekeyError> {
        let destination = storage_key(&new);
        self.0.rekey(&storage_key(old), &destination)?;
        let Some(Slot::Live(moved)) = self.0.slots.get_mut(&destination) else {
            unreachable!("just moved")
        };
        moved.family.rekey(new);

        Ok(())
    }
}

#[cfg(test)]
impl OperatorFamilyCatalog {
    pub(in crate::context) fn checked_id(&self, key: &OperatorFamilyKey) -> OperatorFamilyId {
        let encoded = storage_key(key);
        let binding = self.0.get(&encoded).unwrap();
        assert_eq!(binding.family.key(), key);
        assert_eq!(self.0.by_id(binding.id).unwrap().0, &encoded);
        binding.id
    }

    pub(in crate::context) fn has_id(&self, id: OperatorFamilyId) -> bool {
        self.0.by_id(id).is_some()
    }

    pub(in crate::context) fn assert_deleted(
        &self,
        key: &OperatorFamilyKey,
        original: &OperatorFamily,
        source: &SourcePathWithSpan,
    ) {
        let (removed, location) = self.0.deleted(&storage_key(key)).unwrap();
        let location = location.as_ref().unwrap();
        assert_eq!(location.source_path(), source.source_path());
        assert_eq!(location.span(), source.span());
        assert_eq!(&removed.family, original);
        assert!(!self.has_id(removed.id));
    }
}

impl OperatorFamilyCatalog {
    pub(crate) fn frozen_operator_family_binding(
        &self,
        key: &String,
    ) -> Option<&OperatorFamilyBinding> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_operator_family_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorFamilyBinding>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_operator_family_key(&self, id: OperatorFamilyId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
