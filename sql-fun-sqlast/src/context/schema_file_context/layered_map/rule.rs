//! Rule storage keeps creation identity separate from SQL ownership.
use crate::{
    catalog_objects::Rule,
    context::{
        CatalogLayerAccess, FrozenBaseContext, RuleInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError, field, full_name,
        },
    },
    sem::{AnalysisError, RuleIdentity, SourcePathWithSpan},
};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug)]
pub struct RuleBinding {
    id: RuleId,
    definition: Rule,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RuleId(u64);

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
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.rule_binding_entry(CatalogLayerAccess(()), key)
            .flatten()
    }
}

impl IdentifiedDefinition<String> for RuleBinding {
    type Id = RuleId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        base.rule_key(CatalogLayerAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RuleCatalog(LayeredCatalogMap<String, RuleBinding>);

impl RuleCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn entry(&self, identity: &RuleIdentity) -> Option<Option<&Rule>> {
        self.rule_binding_entry(&storage_key(identity))
            .map(|slot| slot.map(|binding| &binding.definition))
    }
    pub(crate) fn store(&mut self, identity: RuleIdentity, definition: &Rule) {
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
        if self.0.get(&key).is_some() {
            self.0.remove(&key, source.cloned());
        } else if self.entry(identity).is_none() {
            self.0.mask(&key);
        }
    }
    pub(crate) fn visit_local(&self, mut visit: impl FnMut(&RuleIdentity)) {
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
    fn checked_id(catalog: &FrozenBaseContext, identity: &RuleIdentity) -> RuleId {
        catalog
            .rule_binding_entry(CatalogLayerAccess(()), &storage_key(identity))
            .flatten()
            .unwrap()
            .id
    }

    use crate::{
        StringSpan,
        context::{
            MutSourcePathWithSpan, ParseContext, RuleInfoRead, RuleInfoWrite, TableInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead, DependencyKind},
            schema_file_context::layered_map::rule::{RuleCatalog, RuleId, storage_key},
        },
        sem::{RuleIdentity, SourcePathWithSpan},
        test_helpers::{
            self, apply, name, resolve_postgres, rule_catalog, schema,
            schema_creation_child as child,
        },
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
    fn test_context_preserves_masks_and_bindings() -> testresult::TestResult {
        let root = rule_catalog();
        let sql = "CREATE RULE audit AS ON UPDATE TO items DO NOTHING";
        let mut layer = child(root.clone().freeze());
        let statement = resolve_postgres(sql, &mut layer)?;
        let definition = statement.rule().unwrap();
        let context = definition.apply(layer)?;
        let installed = context
            .rule(&RuleIdentity::new(&name("items"), "audit"))
            .unwrap();
        let key = installed.identity();
        let root = root.register_rule(definition)?;
        let snapshot = root.clone().freeze();
        let id = checked_id(&snapshot, key);
        let cancelled = root.clone().cancel_rule(key)?.freeze();
        assert!(matches!(
            child(cancelled).inner.catalog.rules.entry(key),
            Some(None)
        ));
        let inherited = child(root.freeze());
        assert_eq!(inherited.inner.catalog.rules.checked_id(key), id);
        let masked = child(inherited.cancel_rule(key)?.freeze()).freeze();
        assert!(matches!(
            masked.rule_binding_entry(CatalogLayerAccess(()), &storage_key(key)),
            Some(None)
        ));
        assert!(masked.rule_key(CatalogLayerAccess(()), id).is_none());
        let recreated = child(masked).register_rule(definition)?.freeze();
        assert_ne!(checked_id(&recreated, key), id);
        assert!(recreated.rule(key).is_some());
        assert_eq!(checked_id(&snapshot, key), id);
        assert!(snapshot.rule(key).is_some());
        Ok(())
    }

    #[test]
    fn replacing_rule_changes_body_edges_only() -> testresult::TestResult {
        let parent = schema(&[
            "CREATE TABLE owner_table(i integer)",
            "CREATE TABLE s(i integer)",
            "CREATE TABLE t(i integer)",
            "CREATE RULE audit AS ON UPDATE TO owner_table DO SELECT i FROM s",
        ])?
        .freeze();
        let owner = name("owner_table");
        let key = RuleIdentity::new(&owner, "audit").bind_in_catalog(&parent);
        let id = checked_id(&parent, &key);
        let updated = apply(
            child(parent.clone()),
            "CREATE OR REPLACE RULE audit AS ON UPDATE TO owner_table DO SELECT i FROM t",
        )?
        .freeze();
        assert_eq!(checked_id(&updated, &key), id);
        let rule = DependencyIdentity::Rule(Arc::new(key.clone()));
        let [old, new] = ["s", "t"].map(|table| {
            DependencyIdentity::TableColumn(
                parent.get_table_impl(&name(table)).unwrap().id(),
                "i".into(),
            )
        });
        for (catalog, present, absent) in [(&parent, &old, &new), (&updated, &new, &old)] {
            let table = catalog.get_table_impl(&owner).unwrap();
            assert_eq!(
                test_helpers::rule_identities(&test_helpers::ownership_test_layer(catalog), &owner),
                vec![key.clone()]
            );
            let edges = catalog.direct_dependencies(&rule);
            assert!(edges.iter().any(|edge| edge.target()
                == &DependencyIdentity::Table(table.id())
                && edge.kind() == DependencyKind::Owned));
            assert!(
                edges
                    .iter()
                    .any(|edge| edge.target() == present && edge.kind() == DependencyKind::Normal)
            );
            assert!(!edges.iter().any(|edge| edge.target() == absent));
            assert!(
                !catalog
                    .direct_dependents(absent)
                    .iter()
                    .any(|edge| edge.dependent() == &rule)
            );
        }
        Ok(())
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
        let id = checked_id(&parent, &bound);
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
            test_helpers::rule_identities(&rejected, &name("t")),
            vec![bound.clone()]
        );
        assert_eq!(checked_id(&rejected.freeze(), &bound), id);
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
            assert_eq!(checked_id(&current, &bound), id);
            let updated = apply(child(current), sql)?;
            assert!(updated.problems().is_empty(), "{:?}", updated.problems());
            assert_eq!(
                updated.dependency_targets(&edge),
                parent.dependency_targets(&edge)
            );
            current = updated.freeze();
        }
        assert_eq!(checked_id(&current, &bound), id);
        assert!(current.rule(&named).is_none());
        assert_eq!(
            test_helpers::rule_identities(
                &test_helpers::ownership_test_layer(&current),
                &name("renamed")
            ),
            vec![bound.clone()]
        );
        let recreated = apply(
            child(current),
            "DROP RULE audit ON renamed; CREATE RULE audit AS ON UPDATE TO renamed DO NOTHING",
        )?
        .freeze();
        assert_ne!(checked_id(&recreated, &bound), id);
        assert_eq!(checked_id(&parent, &bound), id);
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
        let id = checked_id(&parent, &identity);
        let updated = apply(
            child(parent.clone()),
            "CREATE OR REPLACE VIEW v AS SELECT i FROM t",
        )?
        .freeze();
        assert_eq!(checked_id(&updated, &identity), id);
        let edge = DependencyIdentity::Rule(Arc::new(identity.clone()));
        let owner = DependencyIdentity::View(identity.view_id().unwrap());
        let internal = parent.direct_dependencies(&edge);
        assert_eq!(internal.len(), 1);
        assert_eq!(internal[0].target(), &owner);
        assert_eq!(internal[0].kind(), DependencyKind::Internal);
        assert_eq!(updated.direct_dependencies(&edge), internal);
        let [s, t] = ["s", "t"].map(|table| parent.get_table_impl(&name(table)).unwrap().id());
        for (catalog, present, absent) in [(&parent, s, t), (&updated, t, s)] {
            assert_eq!(
                test_helpers::rule_identities(
                    &test_helpers::ownership_test_layer(catalog),
                    &name("v")
                ),
                vec![identity.clone()]
            );
            let tables = catalog.rule(&identity).unwrap().dependencies().tables();
            assert!(tables.contains(&present));
            assert!(!tables.contains(&absent));
            let targets = catalog.dependency_targets(&owner);
            assert!(targets.contains(&DependencyIdentity::TableColumn(present, "i".into())));
            assert!(!targets.contains(&DependencyIdentity::TableColumn(absent, "i".into())));
        }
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
        let id = checked_id(&parent, &identity);
        let mut layer = child(parent.clone());
        let source = SourcePathWithSpan::new("remove.sql", &StringSpan::new(17, sql.len()));
        layer.set_source_path_with_span(&source);
        let dropped = apply(layer, sql)?;
        dropped
            .catalog()
            .rules
            .assert_deleted(&identity, id, &source);
        let next = child(dropped.freeze());
        assert!(next.rule(&identity).is_none());
        assert_eq!(checked_id(&parent, &identity), id);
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
        definition: Rule,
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
    use crate::context::{CatalogLayerAccess, FrozenBaseContext, RuleId};
    fn checked_id(catalog: &FrozenBaseContext, identity: &RuleIdentity) -> RuleId {
        catalog
            .rule_binding_entry(CatalogLayerAccess(()), &storage_key(identity))
            .flatten()
            .unwrap()
            .id
    }

    use crate::{
        context::{
            ParseContext, RuleInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
            schema_file_context::layered_map::rule::{RuleUpdates, storage_key},
        },
        sem::RuleIdentity,
        test_helpers::{self, name, schema, schema_creation_child as child},
    };
    use std::sync::Arc;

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
        let original =
            test_helpers::rule_identities(&test_helpers::ownership_test_layer(&parent), &name("t"));
        assert_eq!(original.len(), 2);
        assert_eq!(test_helpers::rule_identities(&layer, &name("t")), original);
        for key in [&a, &b] {
            assert!(original.contains(key));
            let rule = DependencyIdentity::Rule(Arc::new(key.clone()));
            let edges = parent.direct_dependencies(&rule);
            assert!(!edges.is_empty());
            assert_eq!(layer.direct_dependencies(&rule), edges);
        }
        let mut accepted = RuleUpdates::default();
        accepted.prepare(catalog, &a, first)?;
        accepted.commit(&mut layer.inner.catalog.rules);
        assert!(layer.catalog().rules.0.deleted(&storage_key(&a)).is_none());
        let next = child(layer.freeze()).freeze();
        assert!(matches!(
            next.rule_binding_entry(CatalogLayerAccess(()), &storage_key(&a)),
            Some(None)
        ));
        assert_eq!(checked_id(&next, &c), id);
        assert_eq!(checked_id(&parent, &a), id);
        Ok(())
    }
}

impl RuleCatalog {
    pub(crate) fn rule_binding_entry(&self, key: &String) -> Option<Option<&RuleBinding>> {
        self.0.effective_entry(key, |base, key| {
            base.rule_binding_entry(CatalogLayerAccess(()), key)
        })
    }

    pub(crate) fn rule_key(&self, id: RuleId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
