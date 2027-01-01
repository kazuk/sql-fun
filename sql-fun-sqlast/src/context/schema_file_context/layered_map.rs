mod access_method;
mod collation;
mod configuration;
mod conversion;
pub(in crate::context) mod dictionary;
mod event_trigger;
mod extension;
pub(in crate::context) mod fdw;
mod language;
mod large_object;
mod operator;
mod operator_class;
mod operator_family;
mod parser;
pub(in crate::context) mod routine_catalog;
mod rule;
pub(in crate::context) mod server;
mod tablespace;
mod template;
mod transform;
mod trigger;
pub(in crate::context) mod type_catalog;
pub(in crate::context) mod user_mapping;

pub(crate) use self::{
    access_method::AccessMethodCatalog,
    collation::{CollationBinding, CollationCatalog},
    configuration::ConfigurationCatalog,
    conversion::ConversionCatalog,
    event_trigger::{EventTriggerBinding, EventTriggerCatalog},
    extension::{ExtensionBinding, ExtensionCatalog},
    fdw::ForeignDataWrapperBinding,
    language::LanguageBinding,
    large_object::LargeObjectCatalog,
    operator::{OperatorCatalog, OperatorRecord},
    operator_class::OperatorClassBinding,
    operator_family::{OperatorFamilyBinding, OperatorFamilyCatalog},
    parser::ParserCatalog,
    rule::{RuleBinding, RuleCatalog, RuleId},
    tablespace::TablespaceCatalog,
    transform::{TransformBinding, TransformCatalog, TransformId},
    trigger::{TriggerBinding, TriggerCatalog, TriggerId},
};
pub(in crate::context) use self::{
    language::LanguageCatalog, operator_class::OperatorClassCatalog, rule::RuleUpdates,
    template::TemplateCatalog, trigger::TriggerUpdates,
};
use crate::{TrieMap, context::FrozenBaseContext, names::FullName, sem::AnalysisError};
use std::{collections::HashMap, fmt::Write, hash::Hash, marker::PhantomData};

// Compound keys follow identifier equality independently of SQL display quoting.
fn field(key: &mut String, text: &str) {
    write!(key, "{}:{text}", text.len()).expect("writing to String");
}

fn full_name(key: &mut String, name: &FullName) {
    for part in [
        name.catalog().map(|n| n.as_str()),
        name.schema().map(|n| n.as_str()),
    ] {
        if let Some(text) = part {
            key.push('1');
            field(key, text);
        } else {
            key.push('0');
        }
    }
    field(key, name.name().as_str());
}

pub(in crate::context) trait Definition<K>: Clone {
    type Deletion: Clone + std::fmt::Debug;
    fn inherited_deletion<'a>(
        _base: &'a FrozenBaseContext,
        _key: &K,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        None
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &K) -> Option<&'a Self>;
}

pub(in crate::context) trait IdentifiedDefinition<K>: Definition<K> {
    type Id: Copy + Eq + Hash;
    fn identity(&self) -> Self::Id;
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&K>;
}

#[derive(Clone, Debug)]
enum Slot<V, D> {
    Live(V),
    // A move or explicit cancellation without a retained definition.
    Masked,
    Dropped(Box<V>, D),
}

impl<V, D> Slot<V, D> {
    const fn live(&self) -> Option<&V> {
        match self {
            Self::Live(value) => Some(value),
            Self::Masked | Self::Dropped(_, _) => None,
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

type IdIndex<K, V> = HashMap<<V as IdentifiedDefinition<K>>::Id, K>;

#[derive(Clone, Debug, Default)]
struct KeyOnly;

/// Only local bindings are mutable. A parent ID is a candidate until its
/// effective key resolves back to the requested identity.
#[derive(Clone, Debug)]
pub(in crate::context) struct LayeredCatalogMap<K, V: Definition<K>, I = IdIndex<K, V>> {
    base: Option<FrozenBaseContext>,
    slots: TrieMap<Slot<V, V::Deletion>>,
    keys: I,
    key_type: PhantomData<fn() -> K>,
}

impl<K, V: Definition<K>, I: Default> Default for LayeredCatalogMap<K, V, I> {
    fn default() -> Self {
        Self {
            base: None,
            slots: Default::default(),
            keys: I::default(),
            key_type: PhantomData,
        }
    }
}

impl<K: ToString, V: Definition<K>, I> LayeredCatalogMap<K, V, I> {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self
    where
        I: Default,
    {
        Self {
            base: Some(base.clone()),
            ..Self::default()
        }
    }

    pub(in crate::context) fn get(&self, key: &K) -> Option<&V> {
        self.get_with(key, std::convert::identity, V::inherited)
    }

    // A moved or dropped slot stops lookup even across frozen layers.
    fn effective_entry<'a>(
        &'a self,
        key: &K,
        inherited: impl FnOnce(&'a FrozenBaseContext, &K) -> Option<Option<&'a V>>,
    ) -> Option<Option<&'a V>> {
        if let Some(slot) = self.slots.get(&key.to_string()) {
            Some(slot.live())
        } else {
            inherited(self.base.as_ref()?, key)
        }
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

    fn replace_slot(
        &mut self,
        key: &K,
        slot: Slot<V, V::Deletion>,
    ) -> Option<Slot<V, V::Deletion>> {
        self.slots.insert(&key.to_string(), slot)
    }

    pub(in crate::context) fn is_locally_masked(&self, key: &K) -> bool {
        matches!(
            self.slots.get(&key.to_string()),
            Some(Slot::Masked | Slot::Dropped(_, _))
        )
    }

    pub(in crate::context) fn deleted(&self, key: &K) -> Option<(&V, &V::Deletion)> {
        match self.slots.get(&key.to_string()) {
            Some(Slot::Dropped(value, source)) => Some((value, source)),
            Some(Slot::Live(_) | Slot::Masked) => None,
            None => V::inherited_deletion(self.base.as_ref()?, key),
        }
    }

    fn drop_slot(&mut self, key: &K, deletion: V::Deletion) {
        let encoded = key.to_string();
        if let Some(slot) = self.slots.get_mut(&encoded) {
            if slot.live().is_some() {
                let Slot::Live(value) = std::mem::replace(slot, Slot::Masked) else {
                    unreachable!("validated live catalog slot");
                };
                *slot = Slot::Dropped(Box::new(value), deletion);
            }
        } else if let Some(base) = &self.base
            && let Some(value) = V::inherited(base, key)
        {
            self.slots
                .insert(&encoded, Slot::Dropped(Box::new(value.clone()), deletion));
        }
    }
}

impl<K: ToString, V: Definition<K>> LayeredCatalogMap<K, V, KeyOnly> {
    fn insert_keyed(&mut self, key: &K, value: V) {
        self.replace_slot(key, Slot::Live(value));
    }

    fn remove_keyed(&mut self, key: &K, deletion: V::Deletion) {
        self.drop_slot(key, deletion);
    }
}

impl<K: Eq + Clone + ToString, V: IdentifiedDefinition<K>> LayeredCatalogMap<K, V> {
    pub(in crate::context) fn by_id(&self, id: V::Id) -> Option<(&K, &V)> {
        if let Some(key) = self.keys.get(&id) {
            let Some(Slot::Live(value)) = self.slots.get(&key.to_string()) else {
                panic!("local reverse binding has no matching live catalog slot");
            };
            assert!(
                value.identity() == id,
                "local reverse binding points to a different identity"
            );
            return Some((key, value));
        }
        let key = V::inherited_key(self.base.as_ref()?, id)?;
        let value = self.get(key)?;
        if value.identity() == id {
            Some((key, value))
        } else {
            None
        }
    }

    fn replace_indexed(&mut self, key: &K, slot: Slot<V, V::Deletion>) {
        if let Some(old) = self.replace_slot(key, slot)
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
        self.replace_indexed(key, Slot::Live(value));
        self.keys.insert(id, key.clone());
    }

    pub(in crate::context) fn remove(&mut self, key: &K, deletion: V::Deletion) {
        if let Some(Slot::Live(value)) = self.slots.get(&key.to_string()) {
            let id = value.identity();
            assert!(
                self.keys.get(&id) == Some(key),
                "live catalog slot has no matching local reverse binding"
            );
            self.keys.remove(&id);
        }
        self.drop_slot(key, deletion);
    }

    pub(in crate::context) fn remove_by_id(&mut self, id: V::Id, deletion: V::Deletion) {
        if let Some((key, _)) = self.by_id(id) {
            self.remove(&key.clone(), deletion);
        }
    }

    fn mask(&mut self, key: &K) {
        self.replace_indexed(key, Slot::Masked);
    }

    pub(in crate::context) fn rekey(&mut self, old: &K, new: &K) -> Result<(), RekeyError> {
        let Some(value) = self.get(old) else {
            return Err(RekeyError::MissingSource);
        };
        if self.get(new).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        let value = value.clone();
        self.mask(old);
        self.insert(new, value);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        catalog_objects::Table,
        context::{
            ParseContext, TableInfoRead,
            schema_file_context::layered_map::{LayeredCatalogMap, RekeyError},
        },
        names::FullName,
        test_helpers::{postgres, source_span},
    };

    #[test]
    fn inherited_move_and_removal_preserve_history() -> testresult::TestResult {
        let parent = postgres(
            "CREATE TABLE t(a integer);
             ALTER TABLE t ADD COLUMN b integer;
             CREATE TABLE u(a integer)",
        )?
        .freeze();
        let source = FullName::with_schema("public", "t");
        let destination = FullName::with_schema("public", "u");
        let id = parent.get_table_impl(&source).unwrap().id();
        let mut map = LayeredCatalogMap::<FullName, Table>::new(&parent);
        let other_id = map.get(&destination).unwrap().id();
        assert_eq!(
            map.rekey(&source, &destination),
            Err(RekeyError::OccupiedDestination)
        );
        assert_eq!(map.by_id(id).unwrap().0, &source);
        assert_eq!(map.by_id(other_id).unwrap().0, &destination);
        let deletion = source_span();
        map.remove(
            &FullName::with_schema("public", "missing"),
            deletion.clone(),
        );
        map.remove_by_id(other_id, deletion.clone());
        let (removed, recorded) = map.deleted(&destination).unwrap();
        assert_eq!(removed.id(), other_id);
        assert_eq!(recorded.source_path(), deletion.source_path());
        assert_eq!(recorded.span(), deletion.span());
        assert_eq!(parent.get_table_impl(&destination).unwrap().id(), other_id);
        assert_eq!(
            map.rekey(&destination, &source),
            Err(RekeyError::MissingSource)
        );
        map.rekey(&source, &destination)?;
        assert!(map.deleted(&source).is_none());
        assert!(map.deleted(&destination).is_none());
        assert!(map.get(&source).is_none());
        map.remove(&source, deletion.clone());
        assert!(map.deleted(&source).is_none());
        assert!(map.by_id(other_id).is_none());
        let (key, moved) = map.by_id(id).unwrap();
        assert_eq!(key, &destination);
        assert_eq!(moved.alter_statements().len(), 1);
        let local_history = moved.alter_statements().as_ptr();
        map.remove_by_id(other_id, deletion.clone());
        assert_eq!(map.get(&destination).unwrap().id(), id);
        map.remove_by_id(id, deletion.clone());
        map.remove_by_id(id, deletion.clone());
        let (removed, recorded) = map.deleted(&destination).unwrap();
        assert_eq!(removed.id(), id);
        assert_eq!(removed.alter_statements().as_ptr(), local_history);
        assert_eq!(recorded.source_path(), deletion.source_path());
        assert_eq!(recorded.span(), deletion.span());
        assert!(map.by_id(id).is_none());
        assert_eq!(parent.get_table_impl(&source).unwrap().id(), id);
        Ok(())
    }

    #[test]
    #[should_panic(expected = "local reverse binding has no matching live catalog slot")]
    fn removal_panics_on_dangling_local_reverse_binding() {
        let parent = postgres("CREATE TABLE t(a integer)").unwrap().freeze();
        let key = FullName::with_schema("public", "t");
        let mut map = LayeredCatalogMap::<FullName, Table>::new(&parent);
        let id = map.get(&key).unwrap().id();
        map.keys.insert(id, key);
        map.remove_by_id(id, source_span());
    }
}
