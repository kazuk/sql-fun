use crate::{
    context::{
        FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, LayeredCatalogMap, RekeyError, Slot, field, full_name,
        },
    },
    sem::{OperatorFamily, OperatorFamilyKey, SourcePathWithSpan},
};
use std::sync::atomic::{AtomicU64, Ordering};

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

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct OperatorFamilyId(u64);

impl OperatorFamilyId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("operator family identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Binding {
    id: OperatorFamilyId,
    family: OperatorFamily,
}

impl Definition<String> for Binding {
    type Id = OperatorFamilyId;
    type Deletion = Option<SourcePathWithSpan>;

    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.operator_families()?.0.get(key)
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        Some(base.operator_families()?.0.by_id(id)?.0)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.operator_families()?.0.deleted(key)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OperatorFamilyCatalog(LayeredCatalogMap<String, Binding>);

impl OperatorFamilyCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(in crate::context) fn get(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        Some(&self.0.get(&storage_key(key))?.family)
    }
    pub(in crate::context) fn local(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        Some(&self.0.slots.get(&storage_key(key))?.live()?.family)
    }
    pub(in crate::context) fn shadows(&self, key: &OperatorFamilyKey) -> bool {
        self.0.slots.get(&storage_key(key)).is_some()
    }
    pub(in crate::context) fn visit_local(&self, mut visit: impl FnMut(&OperatorFamilyKey)) {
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
            .map_or_else(OperatorFamilyId::allocate, Definition::identity);
        self.0.insert(&key, Binding { id, family });
    }
    pub(in crate::context) fn remove(
        &mut self,
        key: &OperatorFamilyKey,
        source: Option<&SourcePathWithSpan>,
    ) {
        let key = storage_key(key);
        if let Some(binding) = self.0.get(&key).cloned() {
            self.0.remove(&key, binding, source.cloned());
        }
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
    pub(in crate::context) fn checked_id(&self, key: &OperatorFamilyKey) -> u64 {
        let encoded = storage_key(key);
        let binding = self.0.get(&encoded).unwrap();
        assert_eq!(binding.family.key(), key);
        assert_eq!(self.0.by_id(binding.id).unwrap().0, &encoded);
        binding.id.0
    }

    pub(in crate::context) fn has_id(&self, id: u64) -> bool {
        self.0.by_id(OperatorFamilyId(id)).is_some()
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
        assert_eq!(removed.family.key(), key);
        assert_eq!(removed.family.member_count(), original.member_count());
        for member in original.members() {
            assert!(
                removed
                    .family
                    .members()
                    .any(|item| item.number() == member.number()
                        && item.name() == member.name()
                        && item.is_operator() == member.is_operator())
            );
        }
        assert!(!self.has_id(removed.id.0));
    }
}
