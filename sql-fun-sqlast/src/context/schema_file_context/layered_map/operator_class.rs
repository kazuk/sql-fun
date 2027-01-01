#[cfg(not(test))]
use crate::context::NamedCatalogKind;
use crate::{
    catalog_objects::OperatorClass,
    context::{
        ConflictInfoRead, DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess,
        OperatorClassInfoRead, OperatorFamilyInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError, Slot, field, full_name,
        },
    },
    names::FullName,
    sem::{OperatorClassId, OperatorFamilyKey, SourcePathWithSpan, TypeReference},
};
use std::collections::HashMap;

fn storage_key(name: &FullName, method: &str) -> String {
    let mut encoded = String::new();
    full_name(&mut encoded, name);
    field(&mut encoded, method);
    encoded
}

#[derive(Clone, Debug)]
pub struct OperatorClassBinding {
    id: OperatorClassId,
    class: OperatorClass,
}

impl Definition<String> for OperatorClassBinding {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        OperatorClassInfoRead::frozen_operator_class_binding(base, FrozenCatalogAccess(()), key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        OperatorClassInfoRead::frozen_deleted_operator_class_binding(
            base,
            FrozenCatalogAccess(()),
            key,
        )
    }
}

impl IdentifiedDefinition<String> for OperatorClassBinding {
    type Id = OperatorClassId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        OperatorClassInfoRead::frozen_operator_class_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OperatorClassCatalog {
    map: LayeredCatalogMap<String, OperatorClassBinding>,
    defaults: HashMap<String, HashMap<TypeReference, Vec<OperatorClassId>>>,
}

impl OperatorClassCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            map: LayeredCatalogMap::new(base),
            defaults: HashMap::new(),
        }
    }

    pub(in crate::context) fn get(&self, name: &FullName, method: &str) -> Option<&OperatorClass> {
        self.map.get_with(
            &storage_key(name, method),
            |binding| &binding.class,
            |base, _| base.operator_class_definition(name, method),
        )
    }

    #[cfg(not(test))]
    pub(in crate::context) fn list(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (_, slot) in self.map.slots.iter() {
            if let Some(binding) = slot.live() {
                let class = &binding.class;
                visit(
                    NamedCatalogKind::OperatorClass(class.access_method()),
                    &class.qualified_name(),
                );
            }
        }
    }

    pub(in crate::context) fn shadows(&self, class: &OperatorClass) -> bool {
        self.map
            .slots
            .get(&storage_key(&class.qualified_name(), class.access_method()))
            .is_some()
    }

    pub(in crate::context) fn provider_classes<'a>(
        &'a self,
        family: &OperatorFamilyKey,
    ) -> impl Iterator<Item = &'a OperatorClass> + 'a {
        let family = family.clone();
        self.map
            .slots
            .iter()
            .filter_map(|(_, slot)| slot.live())
            .map(|binding| &binding.class)
            .filter(move |class| class.is_system_required() && class.belongs_to(&family))
    }

    pub(in crate::context) fn defaults<'a>(
        &'a self,
        method: &str,
        input: &TypeReference,
    ) -> impl Iterator<Item = &'a OperatorClass> {
        self.defaults
            .get(method)
            .into_iter()
            .filter_map(|types| types.get(input))
            .flatten()
            .filter_map(|id| self.by_id(*id))
    }

    pub(in crate::context) fn id(&self, name: &FullName, method: &str) -> Option<OperatorClassId> {
        self.get(name, method)?.id()
    }

    pub(in crate::context) fn by_id(&self, id: OperatorClassId) -> Option<&OperatorClass> {
        if let Some((_, binding)) = self.map.by_id(id) {
            return Some(&binding.class);
        }
        let class = self.map.base.as_ref()?.operator_class_by_id(id)?;
        let effective = self.get(&class.qualified_name(), class.access_method())?;
        if effective.id() == Some(id) {
            Some(effective)
        } else {
            None
        }
    }

    fn materialize(&mut self, id: OperatorClassId) -> Option<()> {
        if self.map.by_id(id).is_none() {
            let class = self.by_id(id)?.clone();
            let key = storage_key(&class.qualified_name(), class.access_method());
            self.map.insert(&key, OperatorClassBinding { id, class });
        }
        Some(())
    }
}

impl OperatorClassCatalog {
    pub(in crate::context) fn insert(&mut self, mut class: OperatorClass) -> OperatorClassId {
        let id = OperatorClassId::allocate();
        class.bind(id);
        let key = storage_key(&class.qualified_name(), class.access_method());
        self.index_default(id, &class);
        self.map.insert(&key, OperatorClassBinding { id, class });
        id
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: OperatorClassId,
        source: Option<&SourcePathWithSpan>,
    ) {
        if self.materialize(id).is_none() {
            return;
        }
        let Some((_, binding)) = self.map.by_id(id) else {
            return;
        };
        if let Some(types) = self.defaults.get_mut(binding.class.access_method())
            && let Some(ids) = types.get_mut(&binding.class.input_reference())
        {
            ids.retain(|candidate| *candidate != id);
        }
        self.map.remove_by_id(id, source.cloned());
    }

    pub(in crate::context) fn rekey(
        &mut self,
        id: OperatorClassId,
        new: &FullName,
    ) -> Result<(), RekeyError> {
        let class = self.by_id(id).ok_or(RekeyError::MissingSource)?;
        let method = class.access_method();
        if self.get(new, method).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        let destination = storage_key(new, method);
        let old = storage_key(&class.qualified_name(), method);
        self.materialize(id).ok_or(RekeyError::MissingSource)?;
        self.map.rekey(&old, &destination)?;
        let moved = self.local_mut(&destination);
        moved.class.rename(new);
        let (id, class) = (moved.id, moved.class.clone());
        self.index_default(id, &class);
        Ok(())
    }
}

#[cfg(test)]
mod test_provider_identity {
    use crate::{
        context::{OperatorFamilyInfoRead, ParseContext},
        names::FullName,
        test_helpers::{Masters, schema_creation_child as child},
    };

    #[test]
    fn provider_identity_survives_move_and_name_reuse() {
        let provider = Masters::new().context().freeze();
        let parent = child(provider.clone()).freeze();
        let mut layer = child(parent.clone());
        let old = FullName::with_schema("public", "ops");
        let new = FullName::with_schema("dst", "ops");
        let id = provider.operator_class_id(&old, "btree").unwrap();
        let original = provider.operator_class_by_id(id).unwrap().clone();
        assert_eq!(parent.operator_class_id(&old, "btree"), Some(id));
        let catalog = &mut layer.inner.catalog.operator_classes;
        catalog.rekey(id, &new).unwrap();
        let replacement = catalog.insert(original);
        assert_ne!(id, replacement);
        let moved = layer.freeze();
        let descendant = child(moved.clone()).freeze();
        for snapshot in [&moved, &descendant] {
            assert_eq!(snapshot.operator_class_id(&old, "btree"), Some(replacement));
            assert_eq!(snapshot.operator_class_id(&new, "btree"), Some(id));
            assert_eq!(
                snapshot.operator_class_by_id(id).unwrap().qualified_name(),
                new
            );
        }
        assert_eq!(parent.operator_class_id(&old, "btree"), Some(id));
        assert!(parent.operator_class_id(&new, "btree").is_none());
    }
}

impl OperatorClassCatalog {
    pub(in crate::context) fn move_family(
        &mut self,
        id: OperatorClassId,
        family: &OperatorFamilyKey,
    ) -> Result<(), RekeyError> {
        self.materialize(id).ok_or(RekeyError::MissingSource)?;
        let (key, binding) = self.map.by_id(id).ok_or(RekeyError::MissingSource)?;
        let (key, mut binding) = (key.clone(), binding.clone());
        binding.class.set_family(family);
        self.index_default(id, &binding.class);
        self.map.insert(&key, binding);
        Ok(())
    }

    fn index_default(&mut self, id: OperatorClassId, class: &OperatorClass) {
        if class.default() {
            let ids = self
                .defaults
                .entry(class.access_method().to_owned())
                .or_default()
                .entry(class.input_reference())
                .or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    fn local_mut(&mut self, key: &str) -> &mut OperatorClassBinding {
        let Some(Slot::Live(binding)) = self.map.slots.get_mut(key) else {
            unreachable!("just moved")
        };
        binding
    }
}

#[cfg(test)]
impl OperatorClassCatalog {
    pub(in crate::context) fn assert_deleted(
        &self,
        original: &OperatorClass,
        source: &SourcePathWithSpan,
    ) {
        let key = storage_key(&original.qualified_name(), original.access_method());
        let (binding, deletion) = self.map.deleted(&key).expect("class tombstone");
        assert_eq!(&binding.class, original);
        assert_eq!(Some(binding.id), original.id());
        let deletion = deletion.as_ref().expect("deletion source");
        assert_eq!(deletion.source_path(), source.source_path());
        assert_eq!(deletion.span(), source.span());
        assert!(self.by_id(binding.id).is_none());
    }

    pub(in crate::context) fn has_tombstone(&self, name: &FullName, method: &str) -> bool {
        self.map.deleted(&storage_key(name, method)).is_some()
    }
}

impl OperatorClassCatalog {
    pub(crate) fn frozen_operator_class_binding(
        &self,
        key: &String,
    ) -> Option<&OperatorClassBinding> {
        self.map.get(key)
    }

    pub(crate) fn frozen_deleted_operator_class_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorClassBinding>> {
        self.map.deleted(key)
    }

    pub(crate) fn frozen_operator_class_key(&self, id: OperatorClassId) -> Option<&String> {
        self.map.by_id(id).map(|(key, _)| key)
    }
}
