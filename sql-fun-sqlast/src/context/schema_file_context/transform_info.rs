#[cfg(test)]
use crate::context::TransformCatalog;
use crate::{
    catalog_objects::Transform,
    context::{
        DeletedCatalogBinding, ExtensionInfoRead, FrozenCatalogAccess, SchemaFileContext,
        TransformBinding, TransformId, TransformationInfoRead, TransformationInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::SchemaCatalog,
    },
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentityLegacy, TransformDefinition,
        TransformIdentity,
    },
};
use std::sync::Arc;

impl TransformationInfoRead for SchemaCatalog {
    #[cfg(test)]
    fn test_transforms(&self, _access: FrozenCatalogAccess) -> Option<&TransformCatalog> {
        Some(&self.transforms)
    }

    fn frozen_transform_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&TransformBinding> {
        self.transforms.frozen_transform_binding(key)
    }

    fn frozen_deleted_transform_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TransformBinding>> {
        self.transforms.frozen_deleted_transform_binding(key)
    }

    fn frozen_transform_key(
        &self,
        _access: FrozenCatalogAccess,
        id: TransformId,
    ) -> Option<&String> {
        self.transforms.frozen_transform_key(id)
    }

    fn transformation(&self, identity: &TransformIdentity) -> Option<&Transform> {
        self.transforms.get(identity)
    }
}

impl TransformationInfoWrite for SchemaFileContext {
    fn register_transformation(mut self, definition: &TransformDefinition) -> Self {
        let transform = Transform::from_definition(definition, &self);
        let identity = transform.identity();
        let catalog = &mut self.inner.catalog;
        let registration = DependentTransform::registration(identity, DependencyKind::Normal);
        catalog.clear_dependency_sources_matching(registration.dependent(), |kind| {
            kind == DependencyKind::Normal
        });
        catalog.register_dependency(
            DependencyIdentity::named_type(identity.data_type().clone()),
            registration.clone(),
        );
        catalog.register_dependency(
            DependencyIdentity::Language(identity.language().clone()),
            registration.clone(),
        );
        catalog.transforms.store(&transform);
        self.record_extension_member(&identity.member());
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            ExtensionInfoRead, TransformationInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        sem::SemAst,
        test_helpers::{apply_ownership_sql, installed_transform, schema_layer},
    };
    use std::{path::Path, sync::Arc};

    #[test]
    fn rejected_replacement_preserves_bindings_and_inherited_catalog() -> testresult::TestResult {
        let (parent, definition) = installed_transform()?;
        let identity = definition.identity().clone();
        let member = identity.member();
        let key = DependencyIdentity::Transform(Arc::new(identity.clone()));
        let targets = parent.dependency_targets(&key);
        let update = schema_layer(Path::new("update.sql"), &parent);
        let rejected = apply_ownership_sql(
            update,
            "CREATE OR REPLACE TRANSFORM FOR int LANGUAGE missing_language
             (FROM SQL WITH FUNCTION public.convert(public.unknown_arg[], internal),
              TO SQL WITH FUNCTION public.to_int(internal))",
        )?;
        let SemAst::CreateTransform(statement) = rejected.ast() else {
            panic!("rejected replacement lost its semantic statement")
        };
        assert!(statement.replace());
        assert_eq!(statement.data_type(), identity.data_type());
        assert!(statement.language().identity().is_none());
        assert!(!statement.is_applicable());
        assert!(statement.definition().is_none());
        let from = statement.from_sql().unwrap();
        assert_eq!(from.name(), ["public", "convert"]);
        assert_eq!(
            from.deparse_sql()?,
            r#""public"."convert"("public"."unknown_arg"[], "internal")"#
        );
        assert_eq!(statement.to_sql().unwrap().name(), ["public", "to_int"]);
        let update = rejected.into_context();
        assert_eq!(update.dependency_targets(&key), targets);
        assert_eq!(update.extension_membership(&member), Some("probe"));
        assert_eq!(
            update
                .transformation(&identity)
                .unwrap()
                .from_sql()
                .unwrap()
                .name(),
            definition.from_sql().unwrap().name()
        );
        Ok(())
    }

    #[test]
    fn transform_publication_and_membership_survive_layer_changes() -> testresult::TestResult {
        let (parent, definition) = installed_transform()?;
        let identity = definition.identity().clone();
        let member = identity.member();
        let key = DependencyIdentity::Transform(Arc::new(identity.clone()));
        assert_eq!(parent.extension_membership(&member), Some("probe"));
        let targets = parent.dependency_targets(&key);
        assert_eq!(targets.len(), 3);
        assert!(targets.contains(&DependencyIdentity::Language(identity.language().clone())));
        assert!(targets.contains(&DependencyIdentity::named_type(
            identity.data_type().clone()
        )));
        let mut update = schema_layer(Path::new("update.sql"), &parent);
        for sql in [
            "ALTER EXTENSION probe ADD TRANSFORM FOR int LANGUAGE sql",
            "ALTER EXTENSION probe DROP TRANSFORM FOR bigint LANGUAGE sql",
        ] {
            update = apply_ownership_sql(update, sql)?.into_context();
            assert_eq!(update.dependency_targets(&key), targets);
            assert_eq!(update.extension_membership(&member), Some("probe"));
            assert!(
                update
                    .transformation(&identity)
                    .unwrap()
                    .from_sql()
                    .is_some()
            );
        }
        let update = apply_ownership_sql(
            update,
            "CREATE OR REPLACE TRANSFORM FOR integer LANGUAGE sql
             (TO SQL WITH FUNCTION public.to_int(internal))",
        )?
        .into_context();
        assert_eq!(update.extension_membership(&member), Some("probe"));
        let replaced = update.dependency_targets(&key);
        assert_eq!(replaced.len(), targets.len());
        assert!(targets.iter().all(|target| replaced.contains(target)));
        let released = apply_ownership_sql(
            update,
            "ALTER EXTENSION probe DROP TRANSFORM FOR pg_catalog.int4 LANGUAGE sql",
        )?
        .into_context();
        assert_eq!(released.extension_membership(&member), None);
        assert_eq!(released.dependency_targets(&key).len(), 2);
        assert!(
            released
                .transformation(&identity)
                .unwrap()
                .from_sql()
                .is_none()
        );
        let restored = apply_ownership_sql(
            released,
            "ALTER EXTENSION probe ADD TRANSFORM FOR integer LANGUAGE sql",
        )?
        .into_context();
        assert_eq!(restored.extension_membership(&member), Some("probe"));
        assert_eq!(parent.dependency_targets(&key).len(), 3);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct DependentTransform(Arc<TransformIdentity>);

impl DependentTransform {
    fn registration(identity: &TransformIdentity, kind: DependencyKind) -> DependencyRegistration {
        let identity = Arc::new(identity.clone());
        DependencyRegistration::new(
            DependencyIdentity::Transform(identity.clone()),
            kind,
            Arc::new(Self(identity)),
        )
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> Option<DependencyRegistration> {
        let identity = TransformIdentity::from_member(member)?;
        Some(Self::registration(
            &identity,
            DependencyKind::ExtensionMember,
        ))
    }
}

impl CatalogDependent for DependentTransform {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = self.0.member();
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .transforms
            .remove(&self.0, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod removal_tests {
    use crate::{
        context::{
            ExtensionInfoRead, ParseContext, TransformationInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        sem::SemAst,
        test_helpers::{
            apply, apply_ownership_sql, installed_transform, ownership_context,
            schema_creation_child as child,
        },
    };
    use std::sync::Arc;

    #[test]
    fn detached_transform_survives_conversion_function_removal() -> testresult::TestResult {
        let (parent, definition) = installed_transform()?;
        let context = apply(
            child(parent),
            "ALTER EXTENSION probe DROP TRANSFORM FOR integer LANGUAGE sql;
             DROP EXTENSION probe RESTRICT",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(!context.extension_exists("probe"));
        let retained = context.transformation(definition.identity()).unwrap();
        assert_eq!(retained.from_sql().unwrap().name(), ["public", "convert"]);
        assert_eq!(retained.to_sql().unwrap().name(), ["public", "to_int"]);
        Ok(())
    }

    #[rstest::rstest]
    #[case::direct("DROP EXTENSION probe CASCADE")]
    #[case::indirect(
        "CREATE TABLE public.root (id integer);
        CREATE SEQUENCE public.seq OWNED BY public.root.id;
        ALTER EXTENSION probe ADD SEQUENCE public.seq;
        DROP TABLE public.root CASCADE"
    )]
    fn removal_masks_inherited_transform_and_clears_edges(
        #[case] sql: &str,
    ) -> testresult::TestResult {
        let (parent, definition) = installed_transform()?;
        let identity = definition.identity();
        let key = DependencyIdentity::Transform(Arc::new(identity.clone()));
        let removed = apply(child(parent.clone()), sql)?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.transformation(identity).is_none());
        assert_eq!(removed.extension_membership(&identity.member()), None);
        assert!(removed.dependency_targets(&key).is_empty());
        assert!(parent.transformation(identity).is_some());
        assert_eq!(parent.dependency_targets(&key).len(), 3);
        for target in parent.dependency_targets(&key) {
            assert!(
                parent
                    .registered_dependents(target)
                    .iter()
                    .any(|edge| edge.dependent() == &key)
            );
            assert!(
                removed
                    .registered_dependents(target)
                    .iter()
                    .all(|edge| edge.dependent() != &key)
            );
        }
        Ok(())
    }

    #[rstest::rstest]
    #[case::attached(true)]
    #[case::detached(false)]
    fn type_recreation_binds_a_new_transform(#[case] attached: bool) -> testresult::TestResult {
        let create_type = "CREATE TYPE public.shade AS ENUM ('blue')";
        let create_transform = "CREATE TRANSFORM FOR public.shade LANGUAGE sql (FROM SQL WITH FUNCTION public.convert(internal))";
        let context = apply(
            ownership_context(),
            "CREATE FUNCTION public.convert(internal) RETURNS internal LANGUAGE internal IMMUTABLE AS 'varchar_support'",
        )?;
        let context = apply(context, create_type)?;
        let first = apply_ownership_sql(context, create_transform)?;
        let SemAst::CreateTransform(statement) = first.ast() else {
            unreachable!()
        };
        let old = statement.definition().unwrap().identity().clone();
        let mut context = first.into_context();
        context.enter_extension_script("probe", Some("public"));
        let context = apply(
            child(context.freeze()),
            "ALTER EXTENSION probe ADD TRANSFORM FOR public.shade LANGUAGE sql",
        )?;
        let parent = if attached {
            context
        } else {
            apply(
                context,
                "ALTER EXTENSION probe DROP TRANSFORM FOR public.shade LANGUAGE sql",
            )?
        }
        .freeze();
        let rejected = apply(child(parent.clone()), "DROP TYPE public.shade RESTRICT")?;
        assert!(!rejected.problems().is_empty());
        assert!(rejected.transformation(&old).is_some());
        let removed = apply(child(parent), "DROP TYPE public.shade CASCADE")?;
        assert!(removed.transformation(&old).is_none());
        assert_eq!(removed.extension_exists("probe"), !attached);
        let recreated = apply_ownership_sql(apply(removed, create_type)?, create_transform)?;
        let SemAst::CreateTransform(statement) = recreated.ast() else {
            unreachable!()
        };
        let new = statement.definition().unwrap().identity().clone();
        assert_ne!(old, new);
        let context = recreated.into_context();
        assert!(context.transformation(&old).is_none());
        assert!(context.transformation(&new).is_some());
        Ok(())
    }
}
