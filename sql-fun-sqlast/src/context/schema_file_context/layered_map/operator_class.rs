#[cfg(not(test))]
use crate::context::NamedCatalogKind;
use crate::{
    context::{
        ConflictInfoRead, FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, LayeredCatalogMap, RekeyError, Slot, field, full_name,
        },
    },
    names::FullName,
    sem::{
        OperatorClassDefinition, OperatorClassId, OperatorFamilyKey, SourcePathWithSpan,
        TypeReference,
    },
};
use std::collections::HashMap;

fn storage_key(name: &FullName, method: &str) -> String {
    let mut encoded = String::new();
    full_name(&mut encoded, name);
    field(&mut encoded, method);
    encoded
}

#[derive(Clone, Debug)]
struct Binding {
    id: OperatorClassId,
    class: OperatorClassDefinition,
}

impl Definition<String> for Binding {
    type Id = OperatorClassId;
    type Deletion = Option<SourcePathWithSpan>;

    fn identity(&self) -> Self::Id {
        self.id
    }

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.operator_class_catalog()?.map.get(key)
    }

    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        Some(base.operator_class_catalog()?.map.by_id(id)?.0)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.operator_class_catalog()?.map.deleted(key)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OperatorClassCatalog {
    map: LayeredCatalogMap<String, Binding>,
    defaults: HashMap<String, HashMap<TypeReference, Vec<OperatorClassId>>>,
}

impl OperatorClassCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            map: LayeredCatalogMap::new(base),
            defaults: HashMap::new(),
        }
    }

    pub(in crate::context) fn get(
        &self,
        name: &FullName,
        method: &str,
    ) -> Option<&OperatorClassDefinition> {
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

    pub(in crate::context) fn shadows(&self, class: &OperatorClassDefinition) -> bool {
        self.map
            .slots
            .get(&storage_key(&class.qualified_name(), class.access_method()))
            .is_some()
    }

    pub(in crate::context) fn defaults<'a>(
        &'a self,
        method: &str,
        input: &TypeReference,
    ) -> impl Iterator<Item = &'a OperatorClassDefinition> {
        self.defaults
            .get(method)
            .into_iter()
            .filter_map(|types| types.get(input))
            .flatten()
            .filter_map(|id| self.by_id(*id))
    }

    pub(in crate::context) fn id(&self, name: &FullName, method: &str) -> Option<OperatorClassId> {
        Some(self.map.get(&storage_key(name, method))?.id)
    }

    pub(in crate::context) fn by_id(
        &self,
        id: OperatorClassId,
    ) -> Option<&OperatorClassDefinition> {
        Some(&self.map.by_id(id)?.1.class)
    }

    pub(in crate::context) fn insert(
        &mut self,
        mut class: OperatorClassDefinition,
    ) -> OperatorClassId {
        let id = OperatorClassId::allocate();
        class.bind(id);
        let key = storage_key(&class.qualified_name(), class.access_method());
        self.index_default(id, &class);
        self.map.insert(&key, Binding { id, class });
        id
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: OperatorClassId,
        source: Option<&SourcePathWithSpan>,
    ) {
        let Some((key, binding)) = self.map.by_id(id) else {
            return;
        };
        let (key, binding) = (key.clone(), binding.clone());
        if let Some(types) = self.defaults.get_mut(binding.class.access_method())
            && let Some(ids) = types.get_mut(&binding.class.input_reference())
        {
            ids.retain(|candidate| *candidate != id);
        }
        self.map.remove(&key, binding, source.cloned());
    }

    pub(in crate::context) fn rekey(
        &mut self,
        id: OperatorClassId,
        new: &FullName,
    ) -> Result<(), RekeyError> {
        let (old, binding) = self.map.by_id(id).ok_or(RekeyError::MissingSource)?;
        let method = binding.class.access_method();
        if self.get(new, method).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        let destination = storage_key(new, method);
        let old = old.clone();
        self.map.rekey(&old, &destination)?;
        let moved = self.local_mut(&destination);
        moved.class.rename(new);
        let (id, class) = (moved.id, moved.class.clone());
        self.index_default(id, &class);
        Ok(())
    }

    pub(in crate::context) fn move_family(
        &mut self,
        id: OperatorClassId,
        family: &OperatorFamilyKey,
    ) -> Result<(), RekeyError> {
        let (key, binding) = self.map.by_id(id).ok_or(RekeyError::MissingSource)?;
        let (key, mut binding) = (key.clone(), binding.clone());
        binding.class.set_family(family);
        self.index_default(id, &binding.class);
        self.map.insert(&key, binding);
        Ok(())
    }

    fn index_default(&mut self, id: OperatorClassId, class: &OperatorClassDefinition) {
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

    fn local_mut(&mut self, key: &str) -> &mut Binding {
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
        original: &OperatorClassDefinition,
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
