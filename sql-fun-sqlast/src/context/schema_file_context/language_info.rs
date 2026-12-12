use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::FullName,
    sem::{AnalysisError, CreateLanguage, ExtensionMembershipChange, OwnershipIdentity},
};

#[derive(Debug)]
pub(super) struct DependentLanguage(FullName);

impl DependentLanguage {
    pub(super) fn registration(name: &FullName, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Language(name.clone()),
            kind,
            Arc::new(Self(name.clone())),
        )
    }
}

impl CatalogDependent for DependentLanguage {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let identity = OwnershipIdentity::named(ObjectKind::LANGUAGE, &self.0);
        if let Some(extension) = context.extension_membership(&identity) {
            let change =
                ExtensionMembershipChange::removed(extension, &identity, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context.inner.catalog.ownership.remove(&identity);
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn refresh_language_dependencies(&mut self, language: &CreateLanguage) {
        let name = language.name();
        if language.is_new() {
            self.record_named_extension_member(ObjectKind::LANGUAGE, name);
        }
        let action = DependentLanguage::registration(name, DependencyKind::Normal);
        let catalog = &mut self.inner.catalog;
        catalog.clear_dependency_sources_matching(action.dependent(), |kind| {
            kind == DependencyKind::Normal
        });
        for routine in language.routine_dependencies() {
            catalog.register_dependency(
                DependencyIdentity::Routine(Arc::new(routine.clone())),
                action.clone(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, MutSourcePathWithSpan, OwnershipInfoRead,
            ParseContext,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{OwnershipIdentity, PgBuiltInType, TypeReference},
        test_helpers::{
            TestParseContext, ownership::apply_ownership_sql, schema_layer, source_span,
        },
    };

    #[test]
    fn replacement_updates_only_the_child_dependency_graph() -> testresult::TestResult {
        let mut inventory = TestParseContext::default();
        inventory.setup_type(TypeReference::from_full_name(FullName::with_schema(
            "pg_catalog",
            "language_handler",
        )));
        inventory.setup_type(PgBuiltInType::int4());
        let mut context = schema_layer(std::path::Path::new("language.sql"), &inventory.freeze());
        context.set_source_path_with_span(&source_span());

        for sql in [
            "CREATE EXTENSION lang_owner",
            "CREATE EXTENSION routine_owner",
            "CREATE FUNCTION public.first() RETURNS language_handler LANGUAGE c AS 'symbol'",
            "CREATE FUNCTION public.second() RETURNS language_handler LANGUAGE c AS 'symbol'",
            "CREATE LANGUAGE sample HANDLER public.first",
            "CREATE LANGUAGE another HANDLER public.first",
            "ALTER EXTENSION lang_owner ADD LANGUAGE sample",
            "CREATE FUNCTION public.run() RETURNS integer LANGUAGE sample AS 'body'",
            "ALTER EXTENSION routine_owner ADD FUNCTION public.run()",
            "CREATE PROCEDURE public.invoke() LANGUAGE sample AS 'body'",
            "ALTER EXTENSION routine_owner ADD PROCEDURE public.invoke()",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }

        let parent = context.freeze();
        let mut context = schema_layer(std::path::Path::new("replacement.sql"), &parent);
        context.set_source_path_with_span(&source_span());
        let language_name = FullName::from_local_name("sample");
        let member = OwnershipIdentity::named(ObjectKind::LANGUAGE, &language_name);
        let language = DependencyIdentity::Language(language_name.clone());
        let another = DependencyIdentity::Language(FullName::from_local_name("another"));
        let [first, second, run] = ["first", "second", "run"].map(|name| {
            DependencyIdentity::Routine(
                OwnershipIdentity::with_arguments(
                    ObjectKind::FUNCTION,
                    &FullName::with_schema("public", name),
                    &[],
                )
                .into(),
            )
        });

        let procedure = OwnershipIdentity::with_arguments(
            ObjectKind::PROCEDURE,
            &FullName::with_schema("public", "invoke"),
            &[],
        );
        let invoke = DependencyIdentity::Routine(procedure.clone().into());

        let rejected = apply_ownership_sql(context, "DROP EXTENSION lang_owner RESTRICT")?;
        assert_eq!(rejected.context().problems().len(), 1);
        assert!(rejected.context().extension_exists("lang_owner"));
        assert!(rejected.context().extension_exists("routine_owner"));
        assert_eq!(
            rejected.context().extension_membership(&member),
            Some("lang_owner")
        );
        assert!(
            rejected
                .context()
                .dependency_targets(&run)
                .contains(&language)
        );
        assert!(
            rejected
                .context()
                .registered_dependents(&language)
                .iter()
                .any(|edge| { edge.dependent() == &run && edge.kind() == DependencyKind::Normal })
        );
        let detached = apply_ownership_sql(
            rejected.into_context(),
            "ALTER EXTENSION lang_owner DROP LANGUAGE sample",
        )?
        .into_context();
        assert_eq!(detached.extension_membership(&member), None);
        assert_eq!(
            detached.dependency_targets(&language),
            std::slice::from_ref(&first)
        );
        assert!(detached.dependency_targets(&run).contains(&language));
        assert_eq!(detached.registered_dependents(&language).len(), 2);
        let mut context =
            apply_ownership_sql(detached, "ALTER EXTENSION lang_owner ADD LANGUAGE sample")?
                .into_context();

        for sql in [
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.second",
            "CREATE OR REPLACE FUNCTION public.run() RETURNS integer LANGUAGE another AS 'body'",
            "CREATE OR REPLACE PROCEDURE public.invoke() LANGUAGE another AS 'body'",
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.missing",
            "CREATE OR REPLACE FUNCTION public.run() RETURNS bigint LANGUAGE sample AS 'body'",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }

        assert!(context.dependency_targets(&language).contains(&second));
        assert!(!context.dependency_targets(&language).contains(&first));
        assert!(context.registered_dependents(&second).iter().any(|edge| {
            edge.dependent() == &language && edge.kind() == DependencyKind::Normal
        }));
        assert!(
            !context
                .registered_dependents(&first)
                .iter()
                .any(|edge| { edge.dependent() == &language })
        );
        assert!(context.dependency_targets(&invoke).contains(&another));
        assert!(!context.dependency_targets(&invoke).contains(&language));
        assert_eq!(
            context.extension_membership(&procedure),
            Some("routine_owner")
        );
        assert!(parent.dependency_targets(&invoke).contains(&language));
        assert!(context.dependency_targets(&run).contains(&another));
        assert!(!context.dependency_targets(&run).contains(&language));
        assert!(
            context
                .registered_dependents(&another)
                .iter()
                .any(|edge| { edge.dependent() == &run && edge.kind() == DependencyKind::Normal })
        );
        assert!(
            !context
                .registered_dependents(&language)
                .iter()
                .any(|edge| { edge.dependent() == &run })
        );
        assert_eq!(context.extension_membership(&member), Some("lang_owner"));
        let definitions = context.ownership_definitions(ObjectKind::LANGUAGE, &language_name);
        assert_eq!(
            definitions[0].owner(),
            parent.ownership_definitions(ObjectKind::LANGUAGE, &language_name)[0].owner()
        );
        assert!(parent.dependency_targets(&language).contains(&first));
        assert!(parent.dependency_targets(&run).contains(&language));
        assert!(
            parent
                .registered_dependents(&first)
                .iter()
                .any(|edge| { edge.dependent() == &language })
        );
        assert!(
            parent
                .registered_dependents(&language)
                .iter()
                .any(|edge| { edge.dependent() == &run })
        );

        let dropped = apply_ownership_sql(context, "DROP EXTENSION lang_owner")?.into_context();
        assert!(!dropped.extension_exists("lang_owner"));
        assert!(dropped.extension_exists("routine_owner"));
        assert!(dropped.dependency_targets(&language).is_empty());
        assert!(dropped.registered_dependents(&language).is_empty());
        assert!(
            dropped
                .ownership_definitions(ObjectKind::LANGUAGE, &language_name)
                .is_empty()
        );
        assert_eq!(dropped.extension_membership(&member), None);
        assert_eq!(parent.extension_membership(&member), Some("lang_owner"));
        Ok(())
    }
}
