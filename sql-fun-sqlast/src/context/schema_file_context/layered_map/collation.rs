//! Keep storage identity and qualified names together across schema moves.
use crate::{
    catalog_objects::{Collation, CollationId},
    context::{
        CatalogLayerAccess, CollationInfoRead, ConflictInfoRead, FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError,
        },
    },
    names::FullName,
    sem::SourcePathWithSpan,
};

#[derive(Clone, Debug)]
pub struct CollationBinding {
    id: CollationId,
    definition: Collation,
}

impl Definition<FullName> for CollationBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.collation_binding(CatalogLayerAccess(()), key)
    }
}

impl IdentifiedDefinition<FullName> for CollationBinding {
    type Id = CollationId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        base.collation_key(CatalogLayerAccess(()), id)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CollationCatalog(LayeredCatalogMap<FullName, CollationBinding>);

impl CollationCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(in crate::context) fn lookup(&self, name: &FullName) -> Option<&Collation> {
        self.0.get_with(
            name,
            |binding| &binding.definition,
            |base, key| base.collation_definition(key),
        )
    }

    pub(in crate::context) fn by_id(&self, id: CollationId) -> Option<&Collation> {
        if let Some((_, binding)) = self.0.by_id(id) {
            return Some(&binding.definition);
        }
        let definition = self.0.base.as_ref()?.collation_by_id(id)?;
        let effective = self.lookup(&definition.qualified_name())?;
        if effective.id() == Some(id) {
            Some(effective)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod lookup_tests {
    use crate::{
        context::{ConflictInfoRead, ParseContext},
        names::FullName,
        test_helpers::{Masters, schema_creation_child as child},
    };

    #[test]
    fn builtin_lookup_keeps_encoding_precedence_across_layers() {
        let mut masters = Masters::new();
        masters.add_collation("public", "probe", -1, "c");
        masters.add_collation("public", "probe", 6, "c");
        let parent = child(masters.context().freeze()).freeze();
        let layer = child(parent);
        let key = FullName::with_schema("public", "probe");
        let request = FullName::from_local_name("probe");
        assert_eq!(layer.lookup_collation(&request).resolved_name(), Some(&key));
        assert_eq!(layer.collation_definition(&key).unwrap().encoding(), 6);
    }
}

impl CollationCatalog {
    pub(in crate::context) fn install(&mut self, mut definition: Collation) {
        let id = CollationId::allocate();
        definition.bind(id);
        self.0.insert(
            &definition.qualified_name(),
            CollationBinding { id, definition },
        );
    }

    #[cfg(not(test))]
    pub(crate) fn visit_local(&self, visit: &mut dyn FnMut(&FullName)) {
        for name in self.0.keys.values() {
            visit(name);
        }
    }

    pub(in crate::context) fn visit_schema_keys(
        &self,
        visit: &mut dyn FnMut(&FullName, Option<&str>),
    ) {
        for name in self.0.keys.values() {
            visit(name, None);
        }
    }

    // Builtins live in the qualified provider until a mutation needs a binding.
    fn materialize(&mut self, name: &FullName, definition: &Collation) -> CollationId {
        if let Some(binding) = self.0.get(name) {
            return binding.id;
        }
        let id = definition.id().expect("provider collation is bound");
        self.0.insert(
            name,
            CollationBinding {
                id,
                definition: definition.clone(),
            },
        );
        id
    }

    pub(in crate::context) fn remove(
        &mut self,
        name: &FullName,
        source: Option<&SourcePathWithSpan>,
    ) {
        if self.0.get(name).is_none()
            && !self.0.is_locally_masked(name)
            && let Some(base) = self.0.base.clone()
            && let Some(definition) = base.collation_definition(name)
        {
            self.materialize(name, definition);
        }
        self.0.remove(name, source.cloned());
    }
}

#[cfg(test)]
mod removal_tests {
    use crate::context::{CatalogLayerAccess, CollationInfoRead};

    use crate::{
        StringSpan,
        context::{ConflictInfoRead, MutSourcePathWithSpan, ParseContext},
        names::FullName,
        sem::SourcePathWithSpan,
        test_helpers::{apply, collation_removal_context, schema_creation_child as child},
    };

    #[test]
    fn removal_masks_only_the_selected_provider_definition() {
        let parent = collation_removal_context().freeze();
        let mut layer = child(parent.clone());
        let key = FullName::with_schema("public", "locale_probe");
        let other = FullName::with_schema("other", "locale_probe");
        let original = parent.collation_definition(&key).unwrap();
        let request = FullName::from_local_name("locale_probe");
        assert_eq!(layer.lookup_collation(&request).resolved_name(), Some(&key));
        layer.inner.catalog.collations.remove(&key, None);
        let (removed, _) = layer.catalog().collations.0.deleted(&key).unwrap();
        assert_eq!(&removed.definition, original);
        let removed_id = removed.id;
        let frozen = child(layer.freeze()).freeze();
        assert!(frozen.collation_definition(&key).is_none());
        assert_eq!(
            frozen.lookup_collation(&request).resolved_name(),
            Some(&other)
        );
        assert_eq!(
            frozen.collation_definition(&other),
            parent.collation_definition(&other)
        );
        assert!(
            frozen
                .collation_key(CatalogLayerAccess(()), removed_id)
                .is_none()
        );
    }

    #[rstest::rstest]
    #[case::explicit("DROP COLLATION other.c")]
    #[case::cascade("DROP SCHEMA other CASCADE")]
    fn deletion_retains_binding_and_source(#[case] sql: &str) -> testresult::TestResult {
        let parent = apply(
            collation_removal_context(),
            "CREATE COLLATION other.c (locale='C'); CREATE COLLATION public.c FROM other.c",
        )?
        .freeze();
        let key = FullName::with_schema("other", "c");
        let copy = FullName::with_schema("public", "c");
        let binding = parent
            .collation_binding(CatalogLayerAccess(()), &key)
            .unwrap();
        let source = SourcePathWithSpan::new("remove.sql", &StringSpan::new(17, 45));
        let mut layer = child(parent.clone());
        layer.set_source_path_with_span(&source);
        let removed = apply(layer, sql)?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        let frozen = child(removed.retain_catalog()).freeze();
        let map = &removed.catalog().collations.0;
        assert!(frozen.collation_definition(&key).is_none());
        assert!(
            frozen
                .collation_key(CatalogLayerAccess(()), binding.id)
                .is_none()
        );
        let mut expected_copy = binding.definition.copy_as(&copy);
        expected_copy.bind(
            parent
                .collation_binding(CatalogLayerAccess(()), &copy)
                .unwrap()
                .id,
        );
        assert_eq!(frozen.collation_definition(&copy), Some(&expected_copy));
        assert!(map.by_id(binding.id).is_none());
        let (retired, location) = map.deleted(&key).unwrap();
        let location = location.as_ref().unwrap();
        assert_eq!(location.source_path(), source.source_path());
        assert_eq!(location.span(), source.span());
        assert_eq!(retired.id, binding.id);
        assert_eq!(retired.definition, binding.definition);
        let recreated = apply(
            child(frozen.clone()),
            "CREATE SCHEMA IF NOT EXISTS other; CREATE COLLATION other.c (locale='POSIX')",
        )?;
        let current = &recreated.catalog().collations.0;
        let fresh = current.get(&key).unwrap();
        assert_ne!(fresh.id, binding.id);
        assert_ne!(fresh.definition, binding.definition);
        assert_eq!(current.by_id(fresh.id).unwrap().0, &key);
        assert!(current.by_id(binding.id).is_none());
        assert!(current.deleted(&key).is_none());
        assert!(map.deleted(&key).is_some());
        assert_eq!(
            parent
                .collation_key(CatalogLayerAccess(()), binding.id)
                .unwrap(),
            &key
        );
        Ok(())
    }
}

impl CollationCatalog {
    pub(in crate::context) fn rename_for_schema(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<bool, RekeyError> {
        let Some(original) = self.lookup(old).cloned() else {
            return Ok(false);
        };
        if self.lookup(new).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        let definition = original.copy_as(new);
        let id = self.materialize(old, &original);
        self.0.rekey(old, new)?;
        self.0.insert(new, CollationBinding { id, definition });
        Ok(true)
    }
}

#[cfg(test)]
mod rename_tests {
    use crate::context::{CatalogLayerAccess, CollationInfoRead};

    use crate::{
        context::{ConflictInfoRead, ParseContext, schema_file_context::layered_map::RekeyError},
        names::FullName,
        test_helpers::{Masters, apply, collation_removal_context, schema_creation_child as child},
    };

    #[test]
    fn provider_identity_survives_materialization_and_reuse() {
        let mut masters = Masters::new();
        masters.add_collation("public", "probe", 6, "c");
        let provider = masters.context().freeze();
        let parent = child(provider.clone()).freeze();
        let mut layer = child(parent.clone());
        let old = FullName::with_schema("public", "probe");
        let new = FullName::with_schema("dst", "probe");
        let id = provider.collation_id(&old).unwrap();
        let original = provider.collation_by_id(id).unwrap().clone();
        assert_eq!(parent.collation_id(&old), Some(id));
        let catalog = &mut layer.inner.catalog.collations;
        assert_eq!(catalog.rename_for_schema(&old, &new), Ok(true));
        catalog.install(original);
        let moved = layer.freeze();
        let descendant = child(moved.clone()).freeze();
        for snapshot in [&moved, &descendant] {
            assert_eq!(snapshot.collation_id(&new), Some(id));
            assert_ne!(snapshot.collation_id(&old), Some(id));
            assert_eq!(snapshot.collation_by_id(id).unwrap().qualified_name(), new);
        }
        assert_eq!(parent.collation_id(&old), Some(id));
        assert!(parent.collation_id(&new).is_none());
    }

    #[test]
    fn provider_rename_materializes_only_in_the_child() {
        let mut masters = Masters::new();
        masters.add_collation("public", "probe", 6, "c");
        let provider = masters.context().freeze();
        let parent = child(provider.clone()).freeze();
        let mut layer = child(parent.clone());
        let catalog = &mut layer.inner.catalog.collations;
        let old = FullName::with_schema("public", "probe");
        let new = FullName::with_schema("dst", "probe");
        let original = provider.collation_definition(&old).unwrap().clone();
        assert_eq!(catalog.lookup(&old), Some(&original));
        assert!(catalog.0.get(&old).is_none());
        assert!(catalog.lookup(&new).is_none());

        assert_eq!(catalog.rename_for_schema(&old, &new), Ok(true));
        assert!(catalog.0.is_locally_masked(&old));
        let id = catalog.0.get(&new).unwrap().id;
        let expected = original.copy_as(&new);
        let moved = layer.freeze();
        let descendant = child(moved.clone()).freeze();
        for snapshot in [&moved, &descendant] {
            let key = snapshot.collation_key(CatalogLayerAccess(()), id).unwrap();
            let binding = snapshot
                .collation_binding(CatalogLayerAccess(()), key)
                .unwrap();
            assert_eq!(key, &new);
            assert_eq!(binding.definition.qualified_name(), new);
            assert_eq!(binding.definition, expected);
            assert_eq!(snapshot.collation_definition(&new), Some(&expected));
            assert!(snapshot.collation_definition(&old).is_none());
        }
        for snapshot in [&provider, &parent] {
            assert_eq!(snapshot.collation_definition(&old), Some(&original));
            assert!(snapshot.collation_definition(&new).is_none());
        }
        assert!(parent.collation_key(CatalogLayerAccess(()), id).is_none());
    }

    #[test]
    fn occupied_destination_preserves_both_ids() -> testresult::TestResult {
        let mut layer = apply(
            collation_removal_context(),
            r#"CREATE SCHEMA "a.b"; CREATE SCHEMA a;
               CREATE COLLATION "a.b".c (locale='C');
               CREATE COLLATION a."b.c" (locale='POSIX');"#,
        )?;
        let catalog = &mut layer.inner.catalog.collations;
        let old = FullName::with_schema("a.b", "c");
        let occupied = FullName::with_schema("a", "b.c");
        let first = catalog.0.get(&old).unwrap().clone();
        let second = catalog.0.get(&occupied).unwrap().clone();
        assert_ne!(first.id, second.id);
        assert_eq!(
            catalog.rename_for_schema(&old, &occupied),
            Err(RekeyError::OccupiedDestination)
        );
        for (name, binding) in [(&old, first), (&occupied, second)] {
            assert_eq!(catalog.0.by_id(binding.id).unwrap().0, name);
            assert_eq!(catalog.lookup(name), Some(&binding.definition));
            assert!(!catalog.0.is_locally_masked(name));
        }
        Ok(())
    }

    #[test]
    fn rejected_moves_leave_provider_unmaterialized() {
        let mut layer = collation_removal_context();
        let catalog = &mut layer.inner.catalog.collations;
        let old = FullName::with_schema("public", "locale_probe");
        let occupied = FullName::with_schema("other", "locale_probe");
        let missing = FullName::with_schema("public", "missing");
        let original = catalog.lookup(&old).unwrap().clone();
        let other = catalog.lookup(&occupied).unwrap().clone();
        assert_eq!(
            catalog.rename_for_schema(&old, &occupied),
            Err(RekeyError::OccupiedDestination)
        );
        assert_eq!(catalog.rename_for_schema(&missing, &old), Ok(false));
        assert!(catalog.0.keys.is_empty());
        for name in [&old, &occupied, &missing] {
            assert!(!catalog.0.is_locally_masked(name));
            assert!(catalog.0.get(name).is_none());
        }
        assert_eq!(catalog.lookup(&old), Some(&original));
        assert_eq!(catalog.lookup(&occupied), Some(&other));
    }
}

#[cfg(test)]
mod schema_rename_integration {
    use crate::context::{CatalogLayerAccess, CollationInfoRead};

    use crate::{
        ast::ObjectKind,
        context::{
            ConflictInfoRead, ExtensionInfoRead, ParseContext,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::FullName,
        sem::OwnershipIdentity,
        test_helpers::{apply, collation_removal_context, schema_creation_child as child},
    };

    #[test]
    fn schema_rename_moves_bindings_and_membership() -> testresult::TestResult {
        let parent = apply(
            collation_removal_context(),
            "CREATE EXTENSION bundle;
             CREATE COLLATION other.c (locale='C');
             ALTER EXTENSION bundle ADD COLLATION other.c;",
        )?
        .freeze();
        let old = FullName::with_schema("other", "c");
        let new = FullName::with_schema("dst", "c");
        let binding = parent
            .collation_binding(CatalogLayerAccess(()), &old)
            .unwrap();
        let layer = apply(
            child(parent.clone()),
            "CREATE COLLATION other.local_copy FROM other.c",
        )?;
        let local = FullName::with_schema("other", "local_copy");
        let copy_id = layer.inner.catalog.collations.0.get(&local).unwrap().id;
        assert_ne!(copy_id, binding.id);
        let moved = apply(layer, "ALTER SCHEMA other RENAME TO dst")?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(
            moved.collation_definition(&new).unwrap().qualified_name(),
            new
        );
        let frozen = child(moved.freeze()).freeze();
        for (from, to, id) in [
            (&old, new.clone(), binding.id),
            (&local, FullName::with_schema("dst", "local_copy"), copy_id),
        ] {
            assert!(frozen.collation_definition(from).is_none());
            let key = frozen.collation_key(CatalogLayerAccess(()), id).unwrap();
            let value = frozen
                .collation_binding(CatalogLayerAccess(()), key)
                .unwrap();
            assert_eq!(key, &to);
            assert_eq!(value.definition.qualified_name(), to);
            let mut expected = binding.definition.copy_as(&to);
            expected.bind(id);
            assert_eq!(value.definition, expected);
        }
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &old);
        assert_eq!(parent.extension_membership(&member), Some("bundle"));
        assert_eq!(frozen.extension_membership(&member), None);
        assert_eq!(
            frozen.extension_membership(&OwnershipIdentity::named(ObjectKind::COLLATION, &new)),
            Some("bundle")
        );
        assert_eq!(
            parent
                .collation_key(CatalogLayerAccess(()), binding.id)
                .unwrap(),
            &old
        );
        assert!(
            parent
                .collation_binding(CatalogLayerAccess(()), &new)
                .is_none()
        );
        // Schema-side registrations move. Rebinding dependent names is tracked in #1828.
        let source = DependencyIdentity::Schema("other".into());
        let destination = DependencyIdentity::Schema("dst".into());
        assert!(frozen.registered_dependents(&source).is_empty());
        assert!(parent.registered_dependents(&destination).is_empty());
        for (catalog, schema, count) in [(&parent, &source, 1), (&frozen, &destination, 2)] {
            assert_eq!(
                catalog
                    .registered_dependents(schema)
                    .iter()
                    .filter(|edge| edge.dependent().collation_id().is_some())
                    .count(),
                count
            );
        }
        Ok(())
    }
}

impl CollationCatalog {
    pub(in crate::context) fn collation_binding(
        &self,
        key: &FullName,
    ) -> Option<&CollationBinding> {
        self.0.get(key)
    }

    pub(in crate::context) fn collation_key(&self, id: CollationId) -> Option<&FullName> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
