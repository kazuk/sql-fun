//! Rule storage keeps creation identity separate from SQL ownership.
use crate::{
    context::{
        FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, LayeredCatalogMap, RekeyError, field, full_name,
        },
    },
    sem::{AnalysisError, CreateRule, RuleIdentity, SourcePathWithSpan},
};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug)]
struct RuleBinding {
    id: RuleId,
    definition: CreateRule,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct RuleId(u64);

impl RuleId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("rule identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

fn storage_key(identity: &RuleIdentity) -> String {
    let mut key = String::new();
    if let Some(target) = identity.target() {
        key.push('N');
        full_name(&mut key, target);
    } else if let Some(id) = identity.table_id() {
        key.push('T');
        field(&mut key, &id.storage_id().to_string());
    } else {
        key.push('V');
        field(
            &mut key,
            &identity
                .view_id()
                .expect("view target")
                .storage_id()
                .to_string(),
        );
    }
    field(&mut key, identity.name().name().as_str());
    key
}

#[cfg(test)]
mod key_tests {
    use crate::{
        context::schema_file_context::layered_map::rule::storage_key,
        names::{FullName, LocalName},
        sem::{RuleIdentity, TableId, ViewId},
    };
    #[test]
    fn keys_follow_identity_equality() {
        let mut keys = Vec::new();
        for owner in [
            FullName::with_catalog("db", "a.b", "表:1"),
            FullName::with_catalog("db.a", "b", "表:1"),
            FullName::with_schema("a.b", "表:1"),
            FullName::from_local_name("表:1"),
            FullName::new(&None, &None, &LocalName::quoted_for_test("表:1")),
        ] {
            for name in ["audit", "x:2.表", r#"audit"x"#] {
                let key = RuleIdentity::new(&owner, name);
                keys.push(key.clone());
                for id in [1, 2] {
                    keys.push(key.clone().with_bound_table(TableId::for_test(id)));
                    keys.push(key.clone().with_bound_view(ViewId::for_test(id)));
                }
            }
        }
        for a in &keys {
            for b in &keys {
                assert_eq!(storage_key(a) == storage_key(b), a == b);
            }
        }
    }
}

impl Definition<String> for RuleBinding {
    type Id = RuleId;
    type Deletion = Option<SourcePathWithSpan>;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.rules()?.0.get(key)
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        Some(base.rules()?.0.by_id(id)?.0)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.rules()?.0.deleted(key)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RuleCatalog(LayeredCatalogMap<String, RuleBinding>);

impl RuleCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn entry(&self, identity: &RuleIdentity) -> Option<Option<&CreateRule>> {
        self.0
            .effective_entry(&storage_key(identity), |base| Some(&base.rules()?.0))
            .map(|slot| slot.map(|binding| &binding.definition))
    }
    pub(crate) fn store(&mut self, identity: RuleIdentity, definition: &CreateRule) {
        let definition = definition.for_registration(identity);
        let key = storage_key(definition.identity());
        let id = self
            .0
            .get(&key)
            .map_or_else(RuleId::allocate, |binding| binding.id);
        self.0.insert(&key, RuleBinding { id, definition });
    }
    pub(crate) fn remove(&mut self, identity: &RuleIdentity, source: Option<&SourcePathWithSpan>) {
        let key = storage_key(identity);
        if let Some(binding) = self.0.get(&key).cloned() {
            self.0.remove(&key, binding, source.cloned());
        } else if self.entry(identity).is_none() {
            self.0.mask(&key);
        }
    }
    pub(in crate::context) fn visit_local(&self, mut visit: impl FnMut(&RuleIdentity)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(binding) = slot.live() {
                visit(binding.definition.identity());
            }
        }
    }
}
#[cfg(test)]
mod catalog_tests {
    use crate::{
        StringSpan,
        context::{
            BaseParseContext, MutSourcePathWithSpan, ParseContext, RuleInfoRead, RuleInfoWrite,
            TableInfoRead, ViewInfoRead,
            dependency::DependencyIdentity,
            schema_file_context::layered_map::rule::{RuleCatalog, RuleId, storage_key},
        },
        sem::{RuleIdentity, SourcePathWithSpan},
        test_helpers::{apply, name, schema, schema_creation_child as child},
    };

    use std::sync::Arc;
    impl RuleCatalog {
        pub(super) fn checked_id(&self, identity: &RuleIdentity) -> RuleId {
            let key = storage_key(identity);
            let id = self.0.get(&key).unwrap().id;
            let (reverse, binding) = self.0.by_id(id).unwrap();
            assert_eq!(reverse, &key);
            assert_eq!(binding.definition.identity(), identity);
            id
        }

        fn assert_deleted(
            &self,
            identity: &RuleIdentity,
            id: RuleId,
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
    fn bound_registration_and_inherited_updates_keep_identity() -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE RULE audit AS ON UPDATE TO t DO NOTHING",
        ])?
        .freeze();
        let named = RuleIdentity::new(&name("t"), "audit");
        let bound = named.clone().bind_in_catalog(&parent);
        let id = parent.rules().unwrap().checked_id(&bound);
        let edge = DependencyIdentity::Rule(Arc::new(bound.clone()));
        assert!(!parent.dependency_targets(&edge).is_empty());
        let rejected = apply(
            child(parent.clone()),
            "CREATE OR REPLACE RULE audit AS ON INSERT TO t DO SELECT OLD.i",
        )?;
        assert!(!rejected.problems().is_empty());
        assert_eq!(
            rejected.dependency_targets(&edge),
            parent.dependency_targets(&edge)
        );
        assert_eq!(
            rejected
                .get_table_impl(&name("t"))
                .unwrap()
                .rules()
                .identities(),
            std::slice::from_ref(&bound)
        );
        assert_eq!(rejected.freeze().rules().unwrap().checked_id(&bound), id);
        let mut layer = child(parent.clone());
        let unbound = parent.rule(&bound).unwrap().for_registration(named.clone());
        layer.store_rule(&bound, Some(&unbound));
        let mut current = layer.freeze();
        for sql in [
            "CREATE OR REPLACE RULE audit AS ON UPDATE TO t DO INSTEAD NOTHING",
            "ALTER TABLE t DISABLE RULE audit",
            "ALTER TABLE t RENAME COLUMN i TO j",
            "ALTER TABLE t RENAME TO renamed",
        ] {
            assert_eq!(current.rules().unwrap().checked_id(&bound), id);
            let updated = apply(child(current), sql)?;
            assert!(updated.problems().is_empty(), "{:?}", updated.problems());
            assert_eq!(
                updated.dependency_targets(&edge),
                parent.dependency_targets(&edge)
            );
            current = updated.freeze();
        }
        assert_eq!(current.rules().unwrap().checked_id(&bound), id);
        assert!(current.rule(&named).is_none());
        assert_eq!(
            current
                .get_table_impl(&name("renamed"))
                .unwrap()
                .rules()
                .identities(),
            std::slice::from_ref(&bound)
        );
        let recreated = apply(
            child(current),
            "DROP RULE audit ON renamed; CREATE RULE audit AS ON UPDATE TO renamed DO NOTHING",
        )?
        .freeze();
        assert_ne!(recreated.rules().unwrap().checked_id(&bound), id);
        assert_eq!(parent.rules().unwrap().checked_id(&bound), id);
        Ok(())
    }

    #[test]
    fn replacing_view_keeps_return_rule() -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE TABLE s(i integer)",
            "CREATE VIEW v AS SELECT i FROM t",
            r#"CREATE OR REPLACE RULE "_RETURN" AS ON SELECT TO v DO INSTEAD SELECT i FROM s"#,
        ])?
        .freeze();
        let identity = RuleIdentity::new(&name("v"), "_RETURN").bind_in_catalog(&parent);
        let id = parent.rules().unwrap().checked_id(&identity);
        let updated = apply(
            child(parent.clone()),
            "CREATE OR REPLACE VIEW v AS SELECT i FROM t",
        )?
        .freeze();
        assert_eq!(updated.rules().unwrap().checked_id(&identity), id);
        let edge = DependencyIdentity::Rule(Arc::new(identity.clone()));
        assert!(!parent.dependency_targets(&edge).is_empty());
        assert_eq!(
            updated.dependency_targets(&edge),
            parent.dependency_targets(&edge)
        );
        let view = updated.get_view_impl(&name("v")).unwrap();
        assert_eq!(
            view.rules().unwrap().identities(),
            std::slice::from_ref(&identity)
        );
        assert!(
            updated
                .rule(&identity)
                .unwrap()
                .dependencies()
                .tables()
                .contains(&parent.get_table_impl(&name("t")).unwrap().id())
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::explicit("DROP RULE audit ON t")]
    #[case::dependent("DROP TABLE t CASCADE")]
    fn deletion_source_survives_freeze(#[case] sql: &str) -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE RULE audit AS ON UPDATE TO t DO NOTHING",
        ])?
        .freeze();
        let identity = RuleIdentity::new(&name("t"), "audit").bind_in_catalog(&parent);
        let id = parent.rules().unwrap().checked_id(&identity);
        let mut layer = child(parent.clone());
        let source = SourcePathWithSpan::new("remove.sql", &StringSpan::new(17, sql.len()));
        layer.set_source_path_with_span(&source);
        let next = child(apply(layer, sql)?.freeze()).freeze();
        next.rules().unwrap().assert_deleted(&identity, id, &source);
        assert_eq!(parent.rules().unwrap().checked_id(&identity), id);
        Ok(())
    }
}
// Nothing is published until all dependent edits have been prepared.
#[derive(Default)]
pub(in crate::context) struct RuleUpdates {
    vacated: HashSet<String>,
    replacements: HashMap<String, RuleBinding>,
    sources: HashSet<RuleId>,
}

impl RuleUpdates {
    pub(in crate::context) fn prepare(
        &mut self,
        catalog: &RuleCatalog,
        original: &RuleIdentity,
        definition: CreateRule,
    ) -> Result<(), AnalysisError> {
        let old = storage_key(original);
        let new = storage_key(definition.identity());
        let id = catalog
            .0
            .get(&old)
            .ok_or_else(|| AnalysisError::unexpected_input_error("missing rule during rename"))?
            .id;
        if self.sources.contains(&id) {
            return Err(AnalysisError::unexpected_input_error(
                "duplicate rule in rename batch",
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
            .insert(new, RuleBinding { id, definition });
        Ok(())
    }

    pub(in crate::context) fn commit(self, catalog: &mut RuleCatalog) {
        for key in self.vacated {
            catalog.0.mask(&key);
        }
        for (key, binding) in self.replacements {
            catalog.0.insert(&key, binding);
        }
    }
}

#[cfg(test)]
mod update_tests {
    use crate::{
        context::{
            ParseContext, RuleInfoRead,
            schema_file_context::layered_map::rule::{RuleUpdates, storage_key},
        },
        sem::RuleIdentity,
        test_helpers::{name, schema, schema_creation_child as child},
    };

    #[test]
    fn moves_check_effective_and_pending_keys_before_commit() -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE t(i integer)",
            "CREATE RULE a AS ON UPDATE TO t DO NOTHING",
            "CREATE RULE b AS ON UPDATE TO t DO NOTHING",
        ])?
        .freeze();
        let [a, b, c] = ["a", "b", "c"]
            .map(|local| RuleIdentity::new(&name("t"), local).bind_in_catalog(&parent));
        let mut layer = child(parent.clone());
        let catalog = &layer.inner.catalog.rules;
        let id = catalog.checked_id(&a);
        let other = catalog.checked_id(&b);
        let first = parent.rule(&a).unwrap().for_registration(c.clone());
        let second = parent.rule(&b).unwrap().for_registration(c.clone());
        assert!(
            RuleUpdates::default()
                .prepare(catalog, &a, parent.rule(&b).unwrap().clone())
                .is_err()
        );
        let mut rejected = RuleUpdates::default();
        rejected.prepare(catalog, &a, first.clone())?;
        assert!(rejected.prepare(catalog, &b, second).is_err());
        assert_eq!(catalog.checked_id(&a), id);
        assert_eq!(catalog.checked_id(&b), other);
        assert!(catalog.entry(&c).is_none());
        let mut accepted = RuleUpdates::default();
        accepted.prepare(catalog, &a, first)?;
        accepted.commit(&mut layer.inner.catalog.rules);
        let next = child(layer.freeze()).freeze();
        let moved = next.rules().unwrap();
        assert!(matches!(moved.entry(&a), Some(None)));
        assert!(moved.0.deleted(&storage_key(&a)).is_none());
        assert_eq!(moved.checked_id(&c), id);
        assert_eq!(parent.rules().unwrap().checked_id(&a), id);
        Ok(())
    }
}
