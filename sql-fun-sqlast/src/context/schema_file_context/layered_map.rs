pub(in crate::context) mod routine_catalog;
pub(in crate::context) mod type_catalog;
#[cfg(not(test))]
use crate::context::NamedCatalogKind;
use crate::context::OwnershipInfoRead;
use crate::context::SchemaEntry;
use crate::context::SchemaId;
#[cfg(not(test))]
use crate::context::base_parse_context::Listing;
use crate::names::{FullName, SchemaName};
use crate::sem::SourcePathWithSpan;
use crate::{TrieMap, context::FrozenBaseContext, sem::AnalysisError};
use std::{collections::HashMap, hash::Hash};

pub(in crate::context) trait Definition<K>: Clone {
    type Deletion: Clone + std::fmt::Debug;
    type Id: Copy + Eq + Hash;
    fn inherited_deletion<'a>(
        _base: &'a FrozenBaseContext,
        _key: &K,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        None
    }
    fn identity(&self) -> Self::Id;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &K) -> Option<&'a Self>;
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&K>;
}

#[derive(Clone, Debug)]
enum Slot<V, D> {
    Live(V),
    Moved,
    Dropped(Box<V>, D),
}

impl<V, D> Slot<V, D> {
    const fn live(&self) -> Option<&V> {
        match self {
            Self::Live(value) => Some(value),
            Self::Moved | Self::Dropped(_, _) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(in crate::context) enum RekeyError {
    #[error("missing source for catalog key change")]
    MissingSource,
    #[error("occupied destination for catalog key change")]
    OccupiedDestination,
}

impl From<RekeyError> for AnalysisError {
    fn from(error: RekeyError) -> Self {
        Self::GenericError(Box::new(error))
    }
}

/// Only local bindings are mutable. A parent ID is a candidate until its
/// effective key resolves back to the requested identity.
#[derive(Clone, Debug)]
pub(in crate::context) struct LayeredCatalogMap<K, V: Definition<K>> {
    base: Option<FrozenBaseContext>,
    slots: TrieMap<Slot<V, V::Deletion>>,
    keys: HashMap<V::Id, K>,
}

impl<K, V: Definition<K>> Default for LayeredCatalogMap<K, V> {
    fn default() -> Self {
        Self {
            base: None,
            slots: Default::default(),
            keys: Default::default(),
        }
    }
}

impl<K: Eq + Clone + ToString, V: Definition<K>> LayeredCatalogMap<K, V> {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            base: Some(base.clone()),
            slots: TrieMap::new(),
            keys: HashMap::new(),
        }
    }

    pub(in crate::context) fn get(&self, key: &K) -> Option<&V> {
        self.get_with(key, std::convert::identity, V::inherited)
    }

    fn get_with<'a, T>(
        &'a self,
        key: &K,
        local: impl FnOnce(&'a V) -> T,
        inherited: impl FnOnce(&'a FrozenBaseContext, &K) -> Option<T>,
    ) -> Option<T> {
        match self.slots.get(&key.to_string()) {
            Some(slot) => slot.live().map(local),
            None => inherited(self.base.as_ref()?, key),
        }
    }

    pub(in crate::context) fn by_id(&self, id: V::Id) -> Option<(&K, &V)> {
        let key = match self.keys.get(&id) {
            Some(key) => key,
            None => V::inherited_key(self.base.as_ref()?, id)?,
        };
        let value = self.get(key)?;
        if value.identity() == id {
            Some((key, value))
        } else {
            None
        }
    }

    fn replace(&mut self, key: &K, slot: Slot<V, V::Deletion>) {
        if let Some(old) = self.slots.insert(&key.to_string(), slot)
            && let Some(value) = old.live()
        {
            self.keys.remove(&value.identity());
        }
    }

    pub(in crate::context) fn insert(&mut self, key: &K, value: V) {
        let id = value.identity();
        assert!(
            self.by_id(id).is_none_or(|(current, _)| current == key),
            "use rekey to move a definition"
        );
        self.replace(key, Slot::Live(value));
        self.keys.insert(id, key.clone());
    }

    pub(in crate::context) fn remove(
        &mut self,
        key: &K,
        definition: V,
        deletion: V::Deletion,
    ) -> Option<(&V, &V::Deletion)> {
        if self.get(key)?.identity() != definition.identity() {
            return None;
        }
        // The retained definition owns the object's semantic history.
        self.replace(key, Slot::Dropped(Box::new(definition), deletion));
        self.deleted(key)
    }

    pub(in crate::context) fn deleted(&self, key: &K) -> Option<(&V, &V::Deletion)> {
        match self.slots.get(&key.to_string()) {
            Some(Slot::Dropped(value, source)) => Some((value, source)),
            Some(Slot::Live(_) | Slot::Moved) => None,
            None => V::inherited_deletion(self.base.as_ref()?, key),
        }
    }
    pub(in crate::context) fn rekey(&mut self, old: &K, new: &K) -> Result<(), RekeyError> {
        let Some(value) = self.get(old) else {
            return Err(RekeyError::MissingSource);
        };
        self.move_value(old, new, value.clone())
    }

    fn move_value(&mut self, old: &K, new: &K, value: V) -> Result<(), RekeyError> {
        if self.get(new).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        self.replace(old, Slot::Moved);
        self.insert(new, value);
        Ok(())
    }
}

impl LayeredCatalogMap<String, SchemaEntry> {
    pub(super) fn rename_schema(&mut self, id: SchemaId, new: &str) -> Result<(), RekeyError> {
        let (old, value) = self.by_id(id).ok_or(RekeyError::MissingSource)?;
        self.move_value(&old.clone(), &new.to_owned(), value.clone())
    }
}

impl<V: Definition<FullName>> LayeredCatalogMap<FullName, V> {
    pub(super) fn move_to_schema(
        &mut self,
        id: V::Id,
        namespace: &SchemaName,
    ) -> Result<(FullName, FullName, &V), RekeyError> {
        let (old, value) = self.by_id(id).ok_or(RekeyError::MissingSource)?;
        let old = old.clone();
        let new = old.replace_schema(namespace);
        self.move_value(&old, &new, value.clone())?;
        let moved = self.get(&new).expect("newly installed binding");
        Ok((old, new, moved))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            ParseContext, TableInfoRead,
            schema_file_context::layered_map::{LayeredCatalogMap, RekeyError},
        },
        names::FullName,
        sem::CreateTable,
        test_helpers::{schema_creation::postgres, source_span},
    };

    #[test]
    fn inherited_move_is_atomic_and_preserves_history() -> testresult::TestResult {
        let parent = postgres(
            "CREATE TABLE t(a integer);
             ALTER TABLE t ADD COLUMN b integer;
             CREATE TABLE u(a integer)",
        )?
        .freeze();
        let source = FullName::with_schema("public", "t");
        let destination = FullName::with_schema("public", "u");
        let id = parent.get_table_impl(&source).unwrap().id();
        let mut map = LayeredCatalogMap::<FullName, CreateTable>::new(&parent);
        let other = map.get(&destination).unwrap().clone();
        assert_eq!(
            map.rekey(&source, &destination),
            Err(RekeyError::OccupiedDestination)
        );
        assert_eq!(map.by_id(id).unwrap().0, &source);
        assert_eq!(map.by_id(other.id()).unwrap().0, &destination);
        map.remove(&destination, other.clone(), source_span())
            .unwrap();
        assert_eq!(
            map.rekey(&destination, &source),
            Err(RekeyError::MissingSource)
        );
        map.rekey(&source, &destination)?;
        assert!(map.deleted(&source).is_none());
        assert!(map.deleted(&destination).is_none());
        assert!(map.get(&source).is_none());
        assert!(map.by_id(other.id()).is_none());
        let (key, moved) = map.by_id(id).unwrap();
        assert_eq!(key, &destination);
        assert_eq!(moved.alter_statements().len(), 1);
        assert_eq!(parent.get_table_impl(&source).unwrap().id(), id);
        Ok(())
    }
}

impl Definition<String> for SchemaEntry {
    type Id = SchemaId;
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.deleted_schema(key)
    }
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        OwnershipInfoRead::schema_entry(base, key)
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        OwnershipInfoRead::schema_key(base, id)
    }
}

#[cfg(not(test))]
impl<V: Definition<String>> LayeredCatalogMap<String, V> {
    pub(in crate::context) fn list_unqualified(
        &self,
        kind: NamedCatalogKind<'static>,
        listing: &mut Listing<'_, '_>,
    ) {
        for (key, slot) in self.slots.iter() {
            if slot.live().is_some() {
                listing.include(kind, &FullName::from_local_name(&key));
            }
        }
    }
}
