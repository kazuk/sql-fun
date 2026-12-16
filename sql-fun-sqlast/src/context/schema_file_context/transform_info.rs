use crate::{
    context::{
        SchemaFileContext, TransformationInfoRead, TransformationInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::SchemaCatalog,
    },
    sem::{AnalysisError, OwnershipIdentity, TransformDefinition, TransformIdentity},
};
use std::sync::Arc;

impl TransformationInfoRead for SchemaCatalog {
    fn transformation(&self, identity: &TransformIdentity) -> Option<&TransformDefinition> {
        if let Some(definition) = self.transforms.get(identity) {
            Some(definition)
        } else {
            self.base.transformation(identity)
        }
    }
}

impl TransformationInfoWrite for SchemaFileContext {
    fn register_transformation(mut self, definition: &TransformDefinition) -> Self {
        let identity = definition.identity();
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
        for routine in [definition.from_sql(), definition.to_sql()]
            .into_iter()
            .flatten()
        {
            catalog.register_dependency(
                DependencyIdentity::Routine(Arc::new(routine.clone())),
                registration.clone(),
            );
        }
        catalog
            .transforms
            .insert(identity.clone(), definition.clone());
        self.record_extension_member(&identity.member());
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ExtensionInfoRead, TransformationInfoRead,
            dependency::DependencyIdentity,
        },
        sem::SemAst,
        test_helpers::{
            ownership::{apply_ownership_sql, installed_transform},
            schema_layer,
        },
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
            "CREATE OR REPLACE TRANSFORM FOR int LANGUAGE sql
             (FROM SQL WITH FUNCTION public.convert(integer),
              TO SQL WITH FUNCTION public.to_int(internal))",
        )?;
        let SemAst::CreateTransform(statement) = rejected.ast() else {
            panic!("rejected replacement lost its semantic statement")
        };
        assert!(statement.replace());
        assert_eq!(statement.data_type(), identity.data_type());
        assert_eq!(
            statement.language().identity().unwrap().name(),
            identity.language()
        );
        assert!(!statement.is_applicable());
        assert!(statement.definition().is_none());
        let invalid = statement.from_sql().unwrap();
        assert!(invalid.lookup().identity().is_some());
        assert!(invalid.rejection().is_some());
        let valid = statement.to_sql().unwrap();
        assert_eq!(valid.lookup().identity(), definition.to_sql());
        assert!(valid.rejection().is_none());
        let update = rejected.into_context();
        assert_eq!(update.dependency_targets(&key), targets);
        assert_eq!(update.extension_membership(&member), Some("probe"));
        assert_eq!(
            update.transformation(&identity).unwrap().from_sql(),
            definition.from_sql()
        );
        Ok(())
    }

    #[test]
    fn transform_publication_and_membership_survive_layer_changes() -> testresult::TestResult {
        let (parent, definition) = installed_transform()?;
        let identity = definition.identity().clone();
        let member = identity.member();
        let key = DependencyIdentity::Transform(Arc::new(identity.clone()));
        let from = DependencyIdentity::Routine(Arc::new(definition.from_sql().unwrap().clone()));
        let to = DependencyIdentity::Routine(Arc::new(definition.to_sql().unwrap().clone()));
        assert_eq!(parent.extension_membership(&member), Some("probe"));
        let targets = parent.dependency_targets(&key);
        assert_eq!(targets.len(), 5);
        assert!(targets.contains(&from) && targets.contains(&to));
        assert!(targets.contains(&DependencyIdentity::Language(identity.language().clone())));
        assert!(targets.contains(&DependencyIdentity::named_type(
            identity.data_type().clone()
        )));
        let mut update = schema_layer(Path::new("update.sql"), &parent);
        for sql in [
            "DROP EXTENSION probe CASCADE",
            "ALTER EXTENSION probe ADD TRANSFORM FOR int LANGUAGE sql",
            "ALTER EXTENSION probe DROP TRANSFORM FOR bigint LANGUAGE sql",
            "CREATE OR REPLACE TRANSFORM FOR integer LANGUAGE sql (TO SQL WITH FUNCTION public.convert(internal))",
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
        assert!(!update.dependency_targets(&key).contains(&from));
        assert!(update.dependency_targets(&key).contains(&to));
        assert_eq!(update.extension_membership(&member), Some("probe"));
        let released = apply_ownership_sql(
            update,
            "ALTER EXTENSION probe DROP TRANSFORM FOR pg_catalog.int4 LANGUAGE sql",
        )?
        .into_context();
        assert_eq!(released.extension_membership(&member), None);
        assert_eq!(released.dependency_targets(&key).len(), 3);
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
        assert_eq!(parent.dependency_targets(&key).len(), 5);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct DependentTransform;

impl DependentTransform {
    fn registration(identity: &TransformIdentity, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Transform(Arc::new(identity.clone())),
            kind,
            Arc::new(Self),
        )
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentity,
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
        false
    }

    fn remove(
        &self,
        _context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        AnalysisError::raise_unexpected_input("transform removal is unsupported (#1545)")
    }
}
