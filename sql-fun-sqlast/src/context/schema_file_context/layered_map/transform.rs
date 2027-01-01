//! Transform storage keeps creation identity separate from SQL ownership.
use crate::{
    catalog_objects::Transform,
    context::{
        DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess, TransformationInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, full_name,
        },
    },
    sem::{SourcePathWithSpan, TransformIdentity, TypeReference},
};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug)]
pub struct TransformBinding {
    id: TransformId,
    definition: Transform,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TransformId(u64);

impl TransformId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("transform identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}
impl Definition<String> for TransformBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        TransformationInfoRead::frozen_transform_binding(base, FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        TransformationInfoRead::frozen_deleted_transform_binding(base, FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<String> for TransformBinding {
    type Id = TransformId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        TransformationInfoRead::frozen_transform_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub struct TransformCatalog(LayeredCatalogMap<String, TransformBinding>);

impl TransformCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(crate) fn get(&self, identity: &TransformIdentity) -> Option<&Transform> {
        Some(&self.0.get(&storage_key(identity)?)?.definition)
    }

    pub(crate) fn store(&mut self, definition: &Transform) {
        let key = storage_key(definition.identity()).expect("validated transform type");
        let id = self
            .0
            .get(&key)
            .map_or_else(TransformId::allocate, |entry| entry.id);
        self.0.insert(
            &key,
            TransformBinding {
                id,
                definition: definition.clone(),
            },
        );
    }

    pub(in crate::context) fn remove(
        &mut self,
        identity: &TransformIdentity,
        source: Option<&SourcePathWithSpan>,
    ) {
        if let Some(key) = storage_key(identity) {
            self.0.remove(&key, source.cloned());
        }
    }
}

#[cfg(test)]
mod layer_tests {
    use crate::{
        StringSpan,
        context::{
            MutSourcePathWithSpan, ParseContext, TransformationInfoRead, TransformationInfoWrite,
            schema_file_context::layered_map::transform::storage_key,
        },
        sem::{SemAst, SourcePathWithSpan},
        test_helpers::{
            TestParseContext, apply, apply_ownership_sql, installed_transform,
            schema_creation_child as child,
        },
    };

    #[test]
    fn test_context_preserves_reverse_bindings_across_layers() -> testresult::TestResult {
        let (catalog, definition) = installed_transform()?;
        let identity = definition.identity();
        let key = storage_key(identity).unwrap();
        let changed = apply_ownership_sql(
            child(catalog),
            "CREATE OR REPLACE TRANSFORM FOR integer LANGUAGE sql (TO SQL WITH FUNCTION public.to_int(internal))",
        )?;
        let SemAst::CreateTransform(statement) = changed.ast() else {
            panic!("replacement lost its semantic statement");
        };
        let replacement = statement.definition().unwrap();
        assert!(
            changed
                .context()
                .transformation(identity)
                .unwrap()
                .from_sql()
                .is_none()
        );
        let parent = TestParseContext::default()
            .register_transformation(&definition)
            .freeze();
        let id = parent.transforms().unwrap().0.get(&key).unwrap().id;
        let inherited = child(parent.clone()).freeze();
        assert_eq!(inherited.transforms().unwrap().0.by_id(id).unwrap().0, &key);
        let updated = child(inherited)
            .register_transformation(replacement)
            .freeze();
        assert!(
            updated
                .transformation(identity)
                .unwrap()
                .from_sql()
                .is_none()
        );
        assert_eq!(updated.transforms().unwrap().0.by_id(id).unwrap().0, &key);
        let mut removal = child(updated.clone());
        removal.inner.catalog.transforms.remove(identity, None);
        let masked = child(removal.freeze()).freeze();
        assert!(masked.transformation(identity).is_none());
        assert!(masked.transforms().unwrap().0.by_id(id).is_none());
        let recreated = child(masked.clone())
            .register_transformation(&definition)
            .freeze();
        let map = &recreated.transforms().unwrap().0;
        let new_id = map.get(&key).unwrap().id;
        assert_ne!(new_id, id);
        assert_eq!(map.by_id(new_id).unwrap().0, &key);
        assert!(map.by_id(id).is_none());
        assert!(map.deleted(&key).is_none());
        assert!(masked.transforms().unwrap().0.deleted(&key).is_some());
        assert!(
            updated
                .transformation(identity)
                .unwrap()
                .from_sql()
                .is_none()
        );
        assert!(
            parent
                .transformation(identity)
                .unwrap()
                .from_sql()
                .is_some()
        );
        assert_eq!(parent.transforms().unwrap().0.by_id(id).unwrap().0, &key);
        Ok(())
    }

    #[test]
    fn cascade_retains_initiating_source_and_callbacks() -> testresult::TestResult {
        let (parent, definition) = installed_transform()?;
        let identity = definition.identity();
        let key = storage_key(identity).unwrap();
        let id = parent.transforms().unwrap().0.get(&key).unwrap().id;
        let source = SourcePathWithSpan::new("remove.sql", &StringSpan::new(17, 45));
        let mut layer = child(parent.clone());
        layer.set_source_path_with_span(&source);
        let removed = apply(layer, "DROP EXTENSION probe CASCADE")?.freeze();
        let descendant = child(removed.clone()).freeze();
        for snapshot in [&removed, &descendant] {
            let map = &snapshot.transforms().unwrap().0;
            let (old, location) = map.deleted(&key).unwrap();
            let location = location.as_ref().unwrap();
            assert_eq!(location.source_path(), source.source_path());
            assert_eq!(location.span(), source.span());
            assert_eq!(old.id, id);
            assert_eq!(
                old.definition.from_sql().unwrap().name(),
                ["public", "convert"]
            );
            assert_eq!(
                old.definition.to_sql().unwrap().name(),
                ["public", "to_int"]
            );
            assert!(map.by_id(id).is_none());
        }
        let recreated = child(descendant.clone())
            .register_transformation(&definition)
            .freeze();
        let map = &recreated.transforms().unwrap().0;
        assert_ne!(map.get(&key).unwrap().id, id);
        assert!(map.deleted(&key).is_none());
        assert!(descendant.transforms().unwrap().0.deleted(&key).is_some());
        assert!(parent.transformation(identity).is_some());
        Ok(())
    }
}

fn storage_key(identity: &TransformIdentity) -> Option<String> {
    let mut key = match identity.data_type() {
        TypeReference::Bound(ty) => format!("B{}:{}:", ty.id().catalog_number(), ty.is_array()),
        // Minimal test contexts can resolve a declaration without allocating a type ID.
        TypeReference::Unresolved(ty) => {
            let mut key = format!("U{}:", ty.is_array());
            full_name(&mut key, ty.full_name());
            key
        }
        TypeReference::Failed(_) | TypeReference::Dynamic(_) => return None,
    };
    full_name(&mut key, identity.language());
    Some(key)
}

#[cfg(test)]
mod key_tests {
    use crate::{
        ast::ObjectKind,
        context::{
            ParseContext, TransformationInfoRead, TransformationInfoWrite, TypeId, TypeInfoRead,
            schema_file_context::layered_map::transform::storage_key,
        },
        names::{FullName, LocalName},
        sem::{OwnershipIdentityLegacy, SemAst, TransformIdentity, TypeReference},
        test_helpers::{
            TestParseContext, apply, apply_ownership_sql, installed_transform, record,
            schema_creation_child as child,
        },
    };

    #[test]
    fn keys_follow_identity_equality() {
        let names = [
            FullName::from_local_name("sql"),
            FullName::new(&None, &None, &LocalName::quoted_for_test("sql")),
            FullName::from_local_name("SQL"),
            FullName::from_local_name("a.b:1"),
            FullName::with_schema("a", "b:1"),
            FullName::with_catalog("db", "a", "b:1"),
            FullName::with_schema("db.a", "b:1"),
        ];
        let ids = [TypeId::allocate(), TypeId::allocate()];
        let mut identities = Vec::new();
        for array in [false, true] {
            let bound = ids.map(|id| TypeReference::bound(id, array));
            let unresolved = names
                .iter()
                .map(|name| TypeReference::concrete_type_ref(name, array));
            for ty in bound.into_iter().chain(unresolved) {
                for language in &names {
                    let member = OwnershipIdentityLegacy::with_arguments(
                        ObjectKind::TRANSFORM,
                        language,
                        &[Some(ty.clone())],
                    );
                    let identity = TransformIdentity::from_member(&member).unwrap();
                    let key = storage_key(&identity).unwrap();
                    identities.push((identity, key));
                }
            }
        }
        for (left, left_key) in &identities {
            for (right, right_key) in &identities {
                assert_eq!(left_key == right_key, left == right);
            }
        }
    }

    #[test]
    fn bound_key_survives_type_rename() -> testresult::TestResult {
        let (parent, _) = installed_transform()?;
        let context = apply(child(parent), "CREATE TYPE public.shade AS ENUM ('blue')")?;
        let created = apply_ownership_sql(
            context,
            "CREATE TRANSFORM FOR public.shade LANGUAGE sql (FROM SQL WITH FUNCTION public.convert(internal))",
        )?;
        let SemAst::CreateTransform(statement) = created.ast() else {
            unreachable!()
        };
        let identity = statement.definition().unwrap().identity().clone();
        assert!(matches!(identity.data_type(), TypeReference::Bound(_)));
        let named =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "shade"), false);
        let member = OwnershipIdentityLegacy::with_arguments(
            ObjectKind::TRANSFORM,
            identity.language(),
            &[Some(named)],
        );
        let lookup = TransformIdentity::from_member(&member).unwrap();
        let renamed = apply(
            created.into_context(),
            "ALTER TYPE public.shade RENAME TO color",
        )?;
        let current = renamed
            .type_id_impl(&FullName::with_schema("public", "color"))
            .unwrap();
        assert_eq!(identity.data_type(), &TypeReference::bound(current, false));
        assert!(renamed.transformation(&lookup).is_none());
        assert!(renamed.transformation(&identity).is_some());
        Ok(())
    }

    #[test]
    fn unresolved_transform_lookup_survives_freeze() -> testresult::TestResult {
        let (_, definition) = installed_transform()?;
        let identity = definition.identity();
        let name = FullName::with_schema("pg_catalog", "int4");
        let named = TypeReference::concrete_type_ref(&name, false);
        assert_eq!(identity.data_type(), &named);
        let context = TestParseContext::default().register_transformation(&definition);
        let frozen = context.clone().freeze();
        for catalog in [&context as &dyn TransformationInfoRead, &frozen] {
            let found = catalog.transformation(identity).unwrap();
            assert_eq!(found.identity(), identity);
            assert_eq!(found.from_sql().unwrap().name(), ["public", "convert"]);
            for ty in [
                TypeReference::concrete_type_ref(&name, true),
                TypeReference::concrete_type_ref(&FullName::from_local_name("int4"), false),
                TypeReference::concrete_type_ref(
                    &FullName::with_schema("pg_catalog", "int8"),
                    false,
                ),
                TypeReference::bound(TypeId::allocate(), false),
                named.clone().failed_lookup(),
                record(identity.data_type()),
            ] {
                let member = OwnershipIdentityLegacy::with_arguments(
                    ObjectKind::TRANSFORM,
                    identity.language(),
                    &[Some(ty)],
                );
                let lookup = TransformIdentity::from_member(&member).unwrap();
                assert!(catalog.transformation(&lookup).is_none());
            }
        }
        Ok(())
    }
}

impl TransformCatalog {
    pub(crate) fn frozen_transform_binding(&self, key: &String) -> Option<&TransformBinding> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_transform_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TransformBinding>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_transform_key(&self, id: TransformId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
