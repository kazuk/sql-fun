use crate::{TrieMap, context::FrozenBaseContext, sem::AnalysisError};
use std::{collections::HashMap, hash::Hash};

pub(super) trait Definition<K>: Clone {
    type Deletion: Clone + std::fmt::Debug;
    type Id: Copy + Eq + Hash;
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
pub(super) enum RekeyError {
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
pub(super) struct LayeredCatalogMap<K, V: Definition<K>> {
    base: FrozenBaseContext,
    slots: TrieMap<Slot<V, V::Deletion>>,
    keys: HashMap<V::Id, K>,
}

impl<K: Eq + Clone + ToString, V: Definition<K>> LayeredCatalogMap<K, V> {
    pub(super) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            base: base.clone(),
            slots: TrieMap::new(),
            keys: HashMap::new(),
        }
    }

    pub(super) fn get(&self, key: &K) -> Option<&V> {
        match self.slots.get(&key.to_string()) {
            Some(slot) => slot.live(),
            None => V::inherited(&self.base, key),
        }
    }

    pub(super) fn by_id(&self, id: V::Id) -> Option<(&K, &V)> {
        let key = match self.keys.get(&id) {
            Some(key) => key,
            None => V::inherited_key(&self.base, id)?,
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

    pub(super) fn insert(&mut self, key: &K, value: V) {
        let id = value.identity();
        assert!(
            self.by_id(id).is_none_or(|(current, _)| current == key),
            "use rekey to move a definition"
        );
        self.replace(key, Slot::Live(value));
        self.keys.insert(id, key.clone());
    }

    pub(super) fn remove(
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

    pub(super) fn deleted(&self, key: &K) -> Option<(&V, &V::Deletion)> {
        if let Slot::Dropped(value, source) = self.slots.get(&key.to_string())? {
            Some((value, source))
        } else {
            None
        }
    }

    pub(super) fn rekey(&mut self, old: &K, new: &K) -> Result<(), RekeyError> {
        let Some(value) = self.get(old) else {
            return Err(RekeyError::MissingSource);
        };
        if self.get(new).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        let value = value.clone();
        self.replace(old, Slot::Moved);
        self.insert(new, value);
        Ok(())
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
