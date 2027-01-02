//! Trigger storage keeps creation identity separate from SQL ownership.
use crate::{
    catalog_objects::Trigger,
    context::{
        CatalogLayerAccess, FrozenBaseContext, TriggerInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError, field, full_name,
        },
    },
    sem::{AnalysisError, SourcePathWithSpan, TriggerIdentity, TriggerRelation},
};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug)]
pub struct TriggerBinding {
    id: TriggerId,
    definition: Trigger,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TriggerId(u64);

impl TriggerId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("trigger identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

fn storage_key(identity: &TriggerIdentity) -> String {
    let Some(relation) = identity.bound_relation() else {
        let mut key = String::from("S");
        full_name(&mut key, identity.name());
        return key;
    };
    let mut key = String::from("R");
    match relation {
        TriggerRelation::Named(name) => {
            key.push('N');
            full_name(&mut key, name);
        }
        TriggerRelation::Table(id) => {
            key.push('T');
            field(&mut key, &id.storage_id().to_string());
        }
        TriggerRelation::ForeignTable(id) => {
            key.push('F');
            field(&mut key, &id.storage_id().to_string());
        }
        TriggerRelation::View(id) => {
            key.push('V');
            field(&mut key, &id.storage_id().to_string());
        }
    }
    field(&mut key, identity.name().name().as_str());
    key
}

#[cfg(test)]
mod key_tests {
    use crate::{
        context::schema_file_context::layered_map::trigger::storage_key,
        names::{FullName, LocalName},
        sem::{ForeignTableId, TableId, TriggerIdentity, TriggerRelation, ViewId},
    };
    #[test]
    fn keys_follow_identity_equality() {
        let owner = FullName::with_catalog("db", "a.b", "表:1");
        let a = FullName::with_schema("a", "x:2");
        let b = FullName::with_schema("b", "x:2");
        let plain = FullName::from_local_name("audit");
        let quoted = FullName::new(&None, &None, &LocalName::quoted_for_test("audit"));
        assert_eq!(plain, quoted);
        assert_ne!(plain.to_string(), quoted.to_string());
        let qualified = FullName::with_schema("public", "audit");
        let mut keys = vec![
            TriggerIdentity::postgres(&owner, &a),
            TriggerIdentity::postgres(&owner, &b),
            TriggerIdentity::postgres(&FullName::with_catalog("db.a", "b", "表:1"), &a),
            TriggerIdentity::postgres(&FullName::with_schema("a.b", "表:1"), &a),
            TriggerIdentity::sqlite(&a),
            TriggerIdentity::sqlite(&b),
            TriggerIdentity::sqlite(&owner),
        ];
        for id in [1, 2] {
            for relation in [
                TriggerRelation::Table(TableId::for_test(id)),
                TriggerRelation::ForeignTable(ForeignTableId::for_test(id)),
                TriggerRelation::View(ViewId::for_test(id)),
            ] {
                for trigger in [&plain, &quoted, &qualified, &a] {
                    keys.push(
                        TriggerIdentity::postgres(&owner, trigger)
                            .with_bound_relation(relation.clone()),
                    );
                }
            }
        }
        for left in &keys {
            for right in &keys {
                assert_eq!(storage_key(left) == storage_key(right), left == right);
            }
        }
    }
}

impl Definition<String> for TriggerBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.trigger_binding_entry(CatalogLayerAccess(()), key)
            .flatten()
    }
}

impl IdentifiedDefinition<String> for TriggerBinding {
    type Id = TriggerId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        base.trigger_key(CatalogLayerAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TriggerCatalog(LayeredCatalogMap<String, TriggerBinding>);

impl TriggerCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn entry(&self, identity: &TriggerIdentity) -> Option<Option<&Trigger>> {
        self.trigger_binding_entry(&storage_key(identity))
            .map(|slot| slot.map(|binding| &binding.definition))
    }
    pub(crate) fn store(&mut self, definition: &Trigger) {
        let key = storage_key(definition.identity());
        let id = self
            .0
            .get(&key)
            .map_or_else(TriggerId::allocate, |binding| binding.id);
        self.0.insert(
            &key,
            TriggerBinding {
                id,
                definition: definition.clone(),
            },
        );
    }
    pub(crate) fn remove(
        &mut self,
        identity: &TriggerIdentity,
        source: Option<&SourcePathWithSpan>,
    ) {
        let key = storage_key(identity);
        if self.0.get(&key).is_some() {
            self.0.remove(&key, source.cloned());
        } else if self.entry(identity).is_none() {
            self.0.mask(&key);
        }
    }
    pub(crate) fn visit_local(&self, mut visit: impl FnMut(&TriggerIdentity)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(binding) = slot.live() {
                visit(binding.definition.identity());
            }
        }
    }
}

#[cfg(test)]
mod catalog_tests {
    use crate::context::{CatalogLayerAccess, FrozenBaseContext};
    fn checked_id(catalog: &FrozenBaseContext, identity: &TriggerIdentity) -> TriggerId {
        catalog
            .trigger_binding_entry(CatalogLayerAccess(()), &storage_key(identity))
            .flatten()
            .unwrap()
            .id
    }

    use crate::{
        StringSpan,
        context::{
            MutSourcePathWithSpan, ParseContext, TriggerInfoRead, TriggerInfoWrite,
            schema_file_context::layered_map::trigger::{TriggerCatalog, TriggerId, storage_key},
        },
        sem::{SourcePathWithSpan, TriggerIdentity},
        test_helpers::{
            TestParseContext, apply, apply_ownership_sql, name, schema,
            schema_creation_child as child,
        },
    };

    impl TriggerCatalog {
        pub(super) fn checked_id(&self, identity: &TriggerIdentity) -> TriggerId {
            let key = storage_key(identity);
            let id = self.0.get(&key).unwrap().id;
            let (reverse, binding) = self.0.by_id(id).unwrap();
            assert_eq!(reverse, &key);
            assert_eq!(binding.definition.identity(), identity);
            id
        }

        pub(crate) fn assert_deleted(
            &self,
            identity: &TriggerIdentity,
            id: TriggerId,
            expected: &SourcePathWithSpan,
        ) {
            let key = storage_key(identity);
            assert!(self.0.by_id(id).is_none());
            assert!(matches!(self.entry(identity), Some(None)));
            let (old, location) = self.0.deleted(&key).unwrap();
            assert_eq!(old.id, id);
            let location = location.as_ref().unwrap();
            assert_eq!(location.source_path(), expected.source_path());
            assert_eq!(location.span(), expected.span());
        }
    }

    #[test]
    fn cancellation_of_an_unbound_key_stops_lookup() -> testresult::TestResult {
        let key = TriggerIdentity::postgres(&name("t"), &name("missing"));
        let root = TestParseContext::default();
        assert!(root.trigger(&key).is_none());
        let masked = root.cancel_trigger(&key, None)?.freeze();
        assert!(matches!(
            child(masked).inner.catalog.triggers.entry(&key),
            Some(None)
        ));
        Ok(())
    }

    #[test]
    fn test_context_preserves_masks_and_bindings() -> testresult::TestResult {
        let context = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        ])?;
        let pair = apply_ownership_sql(
            context,
            "CREATE TRIGGER audit BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION f()",
        )?;
        let definition = pair
            .context()
            .trigger(&TriggerIdentity::postgres(&name("t"), &name("audit")))
            .unwrap();
        let key = definition.identity();
        let statement = pair.ast().trigger().unwrap();
        let root = TestParseContext::default().register_trigger(statement)?;
        let snapshot = root.clone().freeze();
        let id = checked_id(&snapshot, key);
        let source = SourcePathWithSpan::new("mask.sql", &StringSpan::new(12, 34));
        let masked = root.cancel_trigger(key, Some(&source))?;
        masked.assert_trigger_removal(key, id, &source);
        let next = child(masked.freeze()).freeze();
        assert!(next.trigger(key).is_none());
        let replacement = child(next).register_trigger(statement)?.freeze();
        assert_ne!(checked_id(&replacement, key), id);
        assert!(replacement.trigger(key).is_some());
        assert_eq!(checked_id(&snapshot, key), id);
        Ok(())
    }

    #[rstest::rstest]
    #[case::explicit("DROP TRIGGER audit ON t")]
    #[case::dependent("DROP FUNCTION f() CASCADE")]
    fn deletion_source_survives_freeze(#[case] sql: &str) -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
            "CREATE TRIGGER audit BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION f()",
        ])?
        .freeze();
        let identity =
            TriggerIdentity::postgres(&name("t"), &name("audit")).bind_in_catalog(&parent);
        let id = checked_id(&parent, &identity);
        let mut layer = child(parent.clone());
        let source = SourcePathWithSpan::new("remove.sql", &StringSpan::new(17, sql.len()));
        layer.set_source_path_with_span(&source);
        let dropped = apply(layer, sql)?;
        dropped
            .catalog()
            .triggers
            .assert_deleted(&identity, id, &source);
        let next = child(dropped.freeze());
        assert!(next.trigger(&identity).is_none());
        assert_eq!(checked_id(&parent, &identity), id);
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_view_removal_retains_source() -> testresult::TestResult {
        use crate::{
            names::FullName,
            test_helpers::{apply_sqlite, sqlite_schema},
        };
        let parent = sqlite_schema(&[
            "CREATE TABLE t(i)",
            "CREATE VIEW v AS SELECT i FROM t",
            "CREATE TRIGGER audit INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
        ])?
        .freeze();
        let identity = TriggerIdentity::sqlite(&FullName::with_schema("main", "audit"));
        let id = checked_id(&parent, &identity);
        let mut layer = child(parent);
        let sql = "DROP VIEW v";
        let source = SourcePathWithSpan::new("view.sql", &StringSpan::new(37, sql.len()));
        layer.set_source_path_with_span(&source);
        let dropped = apply_sqlite(layer, sql)?;
        dropped
            .catalog()
            .triggers
            .assert_deleted(&identity, id, &source);
        let next = child(dropped.freeze());
        assert!(next.trigger(&identity).is_none());
        Ok(())
    }

    #[test]
    fn partition_clones_have_independent_lifetimes() -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE TABLE a(i integer)",
            "CREATE TABLE b(i integer)",
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
            "CREATE TRIGGER audit BEFORE INSERT ON p FOR EACH ROW EXECUTE FUNCTION f()",
            "ALTER TABLE p ATTACH PARTITION a FOR VALUES IN (1)",
            "ALTER TABLE p ATTACH PARTITION b FOR VALUES IN (2)",
        ])?
        .freeze();
        let keys = ["p", "a", "b"].map(|owner| {
            TriggerIdentity::postgres(&name(owner), &name("audit")).bind_in_catalog(&parent)
        });
        let ids = keys.each_ref().map(|key| checked_id(&parent, key));
        assert_ne!(ids[0], ids[1]);
        assert_ne!(ids[0], ids[2]);
        assert_ne!(ids[1], ids[2]);
        let updated = apply(child(parent), "ALTER TABLE p ENABLE ALWAYS TRIGGER audit")?.freeze();
        for (key, id) in keys.iter().zip(ids) {
            assert_eq!(checked_id(&updated, key), id);
        }
        let mut layer = child(updated);
        let sql = "ALTER TABLE p DETACH PARTITION a";
        let source = SourcePathWithSpan::new("detach.sql", &StringSpan::new(51, sql.len()));
        layer.set_source_path_with_span(&source);
        let dropped = apply(layer, sql)?;
        dropped
            .catalog()
            .triggers
            .assert_deleted(&keys[1], ids[1], &source);
        let detached = child(dropped.freeze()).freeze();
        assert!(detached.trigger(&keys[1]).is_none());
        let again = apply(
            child(detached),
            "ALTER TABLE p ATTACH PARTITION a FOR VALUES IN (1)",
        )?
        .freeze();
        assert_ne!(checked_id(&again, &keys[1]), ids[1]);
        assert_eq!(checked_id(&again, &keys[2]), ids[2]);
        assert_eq!(
            again.trigger(&keys[1]).unwrap().partition_parent(),
            Some(&keys[0])
        );
        Ok(())
    }
}

// Validate against the effective catalog and earlier edits in this batch.
// Nothing is published until all dependent edits have been prepared.
#[derive(Default)]
pub(in crate::context) struct TriggerUpdates {
    vacated: HashSet<String>,
    replacements: HashMap<String, TriggerBinding>,
    sources: HashSet<TriggerId>,
}

impl TriggerUpdates {
    pub(in crate::context) fn prepare(
        &mut self,
        catalog: &TriggerCatalog,
        original: &TriggerIdentity,
        definition: Trigger,
    ) -> Result<(), AnalysisError> {
        let old = storage_key(original);
        let new = storage_key(definition.identity());
        let id = catalog
            .0
            .get(&old)
            .ok_or_else(|| AnalysisError::unexpected_input_error("missing trigger during rename"))?
            .id;
        if self.sources.contains(&id) {
            return Err(AnalysisError::unexpected_input_error(
                "duplicate trigger in rename batch",
            ));
        }
        if self.replacements.contains_key(&new)
            || (old != new && !self.vacated.contains(&new) && catalog.0.get(&new).is_some())
        {
            return Err(RekeyError::OccupiedDestination.into());
        }
        self.sources.insert(id);
        if old != new {
            self.vacated.insert(old);
        }
        self.replacements
            .insert(new, TriggerBinding { id, definition });
        Ok(())
    }

    pub(in crate::context) fn commit(self, catalog: &mut TriggerCatalog) {
        for key in self.vacated {
            catalog.0.mask(&key);
        }
        for (key, binding) in self.replacements {
            catalog.0.insert(&key, binding);
        }
    }
}

#[cfg(test)]
mod rename_tests {
    use crate::context::{CatalogLayerAccess, FrozenBaseContext, TriggerId};
    fn checked_id(catalog: &FrozenBaseContext, identity: &TriggerIdentity) -> TriggerId {
        catalog
            .trigger_binding_entry(CatalogLayerAccess(()), &storage_key(identity))
            .flatten()
            .unwrap()
            .id
    }

    use crate::{
        context::{
            ParseContext, TriggerInfoRead,
            dependency::DependencyInfoRead,
            schema_file_context::layered_map::trigger::{TriggerUpdates, storage_key},
        },
        sem::TriggerIdentity,
        test_helpers::{apply, name, schema, schema_creation_child as child},
    };
    #[test]
    fn rejected_batch_preserves_owner_inventory_and_edges() -> testresult::TestResult {
        use crate::{
            context::{TableInfoRead, dependency::DependencyIdentity},
            sem::PartitionChild,
            test_helpers::ownership_test_layer,
        };
        use std::sync::Arc;
        let parent = schema(&[
            "CREATE TABLE a(i integer)",
            "CREATE TABLE b(i integer)",
            "CREATE TABLE c(i integer)",
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
            "CREATE TRIGGER audit BEFORE INSERT ON a FOR EACH ROW EXECUTE FUNCTION f()",
            "CREATE TRIGGER audit BEFORE INSERT ON b FOR EACH ROW EXECUTE FUNCTION f()",
        ])?
        .freeze();
        let [a, b, c] = ["a", "b", "c"].map(|owner| {
            TriggerIdentity::postgres(&name(owner), &name("audit")).bind_in_catalog(&parent)
        });
        let mut layer = child(parent.clone());
        let catalog = &layer.inner.catalog.triggers;
        let id = catalog.checked_id(&a);
        let other = catalog.checked_id(&b);
        let target = PartitionChild::Table(c.table_id().unwrap());
        let first = parent.trigger(&a).unwrap().clone_for_partition(target);
        let second = parent.trigger(&b).unwrap().clone_for_partition(target);
        let mut occupied = TriggerUpdates::default();
        assert!(
            occupied
                .prepare(catalog, &a, parent.trigger(&b).unwrap().clone())
                .is_err()
        );
        let mut batch = TriggerUpdates::default();
        batch.prepare(catalog, &a, first.clone())?;
        assert!(batch.prepare(catalog, &b, second).is_err());
        drop(batch);
        for (key, expected) in [(&a, id), (&b, other)] {
            assert_eq!(catalog.checked_id(key), expected);
            let edge = DependencyIdentity::Trigger(Arc::new(key.clone()));
            assert!(!parent.dependency_targets(&edge).is_empty());
            assert_eq!(
                layer.dependency_targets(&edge),
                parent.dependency_targets(&edge)
            );
            let owner = key.table_id().unwrap();
            assert_eq!(
                crate::test_helpers::trigger_names(&layer, layer.get_table_by_id(owner).unwrap().0),
                crate::test_helpers::trigger_names(
                    &ownership_test_layer(&parent),
                    parent.get_table_by_id(owner).unwrap().0
                )
            );
        }
        assert!(catalog.entry(&c).is_none());
        let mut accepted = TriggerUpdates::default();
        accepted.prepare(catalog, &a, first)?;
        accepted.commit(&mut layer.inner.catalog.triggers);
        assert!(
            layer
                .catalog()
                .triggers
                .0
                .deleted(&storage_key(&a))
                .is_none()
        );
        let next = child(layer.freeze()).freeze();
        assert!(next.trigger(&a).is_none());
        assert_eq!(checked_id(&next, &c), id);
        assert_eq!(checked_id(&parent, &a), id);
        Ok(())
    }

    #[test]
    fn table_rename_preserves_id_and_lists_current_owner() -> testresult::TestResult {
        use crate::context::NamedCatalogKind;
        let parent = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
            "CREATE TRIGGER audit BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION f()",
        ])?
        .freeze();
        let key = TriggerIdentity::postgres(&name("t"), &name("audit")).bind_in_catalog(&parent);
        let id = checked_id(&parent, &key);
        let layer = apply(child(parent.clone()), "ALTER TABLE t RENAME TO renamed")?;
        assert_eq!(layer.inner.catalog.triggers.checked_id(&key), id);
        let mut owners = Vec::new();
        layer.inner.catalog.visit_local_names(&mut |kind, trigger| {
            if let NamedCatalogKind::Trigger(owner) = kind {
                assert_eq!(trigger.name(), name("audit").name());
                owners.push(owner.cloned());
            }
        });
        assert_eq!(owners, [Some(name("renamed"))]);
        assert_eq!(key.current_relation(&parent), Some(&name("t")));
        Ok(())
    }
}

impl TriggerCatalog {
    pub(crate) fn trigger_binding_entry(&self, key: &String) -> Option<Option<&TriggerBinding>> {
        self.0.effective_entry(key, |base, key| {
            base.trigger_binding_entry(CatalogLayerAccess(()), key)
        })
    }

    pub(crate) fn trigger_key(&self, id: TriggerId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
