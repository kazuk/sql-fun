use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    catalog_objects::CollationId,
    context::{
        ConflictInfoRead, ExtensionInfoRead, SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::FullName,
    sem::{AnalysisError, ExtensionMembershipChange, OwnershipIdentity},
};

#[derive(Debug)]
pub struct DependentCollation(CollationId);

impl DependentCollation {
    pub fn drop_named(
        name: &FullName,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(id) = context.collation_id(name) else {
            return Ok(());
        };
        Self(id).remove(context, source)?;
        context.clear_dependencies(&DependencyIdentity::collation(id));
        Ok(())
    }
    pub fn registration(id: CollationId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(DependencyIdentity::collation(id), kind, Arc::new(Self(id)))
    }
}

impl CatalogDependent for DependentCollation {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(name) = context
            .collation_by_id(self.0)
            .map(|collation| collation.qualified_name())
        else {
            return Ok(());
        };
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &name);
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .collations
            .remove(&name, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod test_collation_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            ConflictInfoRead, ExtensionInfoRead, IndexInfoRead, ParseContext, SearchPathWrite,
            TableInfoRead, TypeInfoRead, ViewInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::{ColumnName, FullName, SchemaName},
        sem::OwnershipIdentity,
        test_helpers,
        test_helpers::collation_removal_context,
    };

    #[test]
    fn moved_collation_keeps_dependencies_when_old_name_is_reused() -> testresult::TestResult {
        let parent = test_helpers::apply(
            collation_removal_context(),
            "CREATE SCHEMA original;
             CREATE COLLATION original.probe FROM pg_catalog.\"C\";
             CREATE TABLE public.items (value text COLLATE original.probe);",
        )?
        .freeze();
        let old = FullName::with_schema("original", "probe");
        let new = FullName::with_schema("moved", "probe");
        let original = parent.collation_id(&old).unwrap();
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE COLLATION original.probe FROM pg_catalog.\"C\";",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(moved.collation_id(&new), Some(original));
        assert_ne!(moved.collation_id(&old), Some(original));
        let moved = test_helpers::apply(moved, "DROP COLLATION original.probe RESTRICT;")?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let restricted = test_helpers::apply(moved, "DROP COLLATION moved.probe RESTRICT;")?;
        assert_eq!(restricted.problems().len(), 1);
        let cascaded = test_helpers::apply(restricted, "DROP COLLATION moved.probe CASCADE;")?;
        assert!(cascaded.collation_definition(&new).is_none());
        assert_eq!(parent.collation_id(&old), Some(original));
        Ok(())
    }

    #[test]
    fn moved_composite_attribute_is_not_redirected_to_replacement() -> testresult::TestResult {
        let parent = test_helpers::apply(
            collation_removal_context(),
            "CREATE SCHEMA original;
             CREATE TYPE original.item AS (value text COLLATE public.locale_probe, keep integer);",
        )?
        .freeze();
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE TYPE original.item AS (value text, keep integer);
             DROP COLLATION public.locale_probe CASCADE;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let old = FullName::with_schema("original", "item");
        let new = FullName::with_schema("moved", "item");
        let names = |name| {
            moved
                .get_type_impl(name)
                .unwrap()
                .get_composite_type_columns()
                .names()
        };
        assert_eq!(
            names(&old),
            [ColumnName::from("value"), ColumnName::from("keep")]
        );
        assert_eq!(names(&new), [ColumnName::from("keep")]);
        assert!(
            parent
                .get_type_impl(&FullName::with_schema("original", "item"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn extension_script_collation_is_protected_and_cascades_to_columns() -> testresult::TestResult {
        let mut script = collation_removal_context();
        script.enter_extension_script("locale_probe", Some("public"));
        let installed = test_helpers::apply(
            script,
            "CREATE COLLATION public.script_locale (locale='C');
                 CREATE COLLATION IF NOT EXISTS public.locale_probe (locale='C');",
        )?
        .freeze();
        let name = FullName::with_schema("public", "script_locale");
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &name);
        let project = test_helpers::apply(
            test_helpers::schema_creation_child(installed),
            "CREATE TABLE public.items (keep integer, payload text COLLATE public.script_locale);
                 DROP COLLATION public.script_locale CASCADE;",
        )?;
        assert_eq!(project.problems().len(), 1, "{:?}", project.problems());
        assert_eq!(project.problems()[0].code(), "collation_drop_blocked");
        assert_eq!(project.extension_membership(&member), Some("locale_probe"));
        assert_eq!(
            project.dependency_targets(&test_helpers::extension_identity(&project, "locale_probe")),
            [
                DependencyIdentity::Schema("public".into()),
                DependencyIdentity::collation(project.collation_id(&name).unwrap())
            ]
        );
        let removed = test_helpers::apply(project, "DROP EXTENSION locale_probe CASCADE;")?;
        assert_eq!(removed.problems().len(), 1);
        assert!(removed.collation_definition(&name).is_none());
        assert!(
            removed
                .collation_definition(&FullName::with_schema("public", "locale_probe"))
                .is_some()
        );
        assert_eq!(
            removed
                .get_table_impl(&FullName::with_schema("public", "items"))
                .unwrap()
                .column_names(),
            [ColumnName::from("keep")]
        );
        Ok(())
    }

    // Exercise membership, dependency planning and removal across frozen layers.
    #[test]
    fn extension_drop_applies_bound_collation_dependencies() -> testresult::TestResult {
        let parent = test_helpers::apply(
            collation_removal_context(),
            "CREATE EXTENSION locale_probe;
                 CREATE TABLE public.items (keep text DEFAULT ('a' COLLATE locale_probe), payload text COLLATE locale_probe);
                 CREATE TYPE public.data AS (keep integer, payload text COLLATE locale_probe);
                 CREATE INDEX items_payload ON public.items (payload);
                 CREATE DOMAIN public.payload_domain AS text COLLATE locale_probe;
                 CREATE VIEW public.payload_view AS SELECT 'value' COLLATE locale_probe AS value;
                 ALTER EXTENSION locale_probe ADD COLLATION locale_probe;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "locale_probe");
        let other = FullName::with_schema("other", "locale_probe");
        let table = FullName::with_schema("public", "items");
        let index = FullName::with_schema("public", "items_payload");
        let domain = FullName::with_schema("public", "payload_domain");
        let view = FullName::with_schema("public", "payload_view");
        let composite = FullName::with_schema("public", "data");
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &name);
        let collation = DependencyIdentity::collation(parent.collation_id(&name).unwrap());
        let extension = test_helpers::extension_identity(&parent, "locale_probe");
        let table_id = parent.get_table_impl(&table).unwrap().id();
        let payload = DependencyIdentity::TableColumn(table_id, "payload".into());
        let default = DependencyIdentity::ColumnDefault(table_id, "keep".into());
        assert_eq!(
            parent.dependency_targets(&extension),
            std::slice::from_ref(&collation)
        );
        assert_eq!(
            parent.dependency_targets(&payload),
            std::slice::from_ref(&collation)
        );

        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP EXTENSION locale_probe RESTRICT;",
        )?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        assert_eq!(rejected.extension_membership(&member), Some("locale_probe"));
        assert!(rejected.collation_definition(&name).is_some());
        assert!(rejected.get_index_impl(&index).is_some());
        assert_eq!(
            rejected.dependency_targets(&extension),
            parent.dependency_targets(&extension)
        );
        assert_eq!(
            rejected.dependency_targets(&payload),
            parent.dependency_targets(&payload)
        );

        let detached = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER EXTENSION locale_probe DROP COLLATION public.locale_probe;
                 DROP EXTENSION locale_probe RESTRICT;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert_eq!(detached.extension_membership(&member), None);
        assert!(detached.collation_definition(&name).is_some());
        assert!(detached.get_index_impl(&index).is_some());
        assert!(detached.get_type_impl(&domain).is_some());
        assert!(detached.get_view_impl(&view).is_some());
        assert!(detached.dependency_targets(&extension).is_empty());
        assert!(detached.dependency_targets(&collation).is_empty());
        assert_eq!(
            detached.dependency_targets(&payload),
            std::slice::from_ref(&collation)
        );
        assert!(
            detached
                .registered_dependents(&collation)
                .iter()
                .all(|edge| edge.dependent() != &extension)
        );

        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.set_search_path(&[SchemaName::from("public"), SchemaName::from("other")]);
        let removed = test_helpers::apply(child, "DROP EXTENSION locale_probe CASCADE;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert_eq!(removed.extension_membership(&member), None);
        assert!(removed.collation_definition(&name).is_none());
        assert_eq!(
            removed
                .lookup_collation(&FullName::from_local_name("locale_probe"))
                .resolved_name(),
            Some(&other),
        );
        assert!(removed.registered_dependents(&collation).is_empty());
        assert_eq!(
            removed.get_table_impl(&table).unwrap().column_names(),
            [ColumnName::from("keep")]
        );
        for identity in [&extension, &collation, &payload, &default] {
            assert!(removed.dependency_targets(identity).is_empty());
            assert!(removed.registered_dependents(identity).is_empty());
        }
        assert!(removed.get_index_impl(&index).is_none());
        assert!(removed.get_type_impl(&domain).is_none());
        let Some(data) = removed.get_type_impl(&composite).unwrap().as_composite() else {
            panic!("composite type should survive");
        };
        assert!(data.get_member("keep").is_some());
        assert!(data.get_member("payload").is_none());
        assert!(
            removed
                .get_table_impl(&table)
                .unwrap()
                .get_column_def(&ColumnName::from("keep"))
                .unwrap()
                .default_expression()
                .is_none()
        );
        assert!(removed.get_view_impl(&view).is_none());

        assert_eq!(parent.extension_membership(&member), Some("locale_probe"));
        assert!(parent.collation_definition(&name).is_some());
        assert_eq!(
            parent.get_table_impl(&table).unwrap().column_names().len(),
            2
        );
        assert!(parent.get_index_impl(&index).is_some());
        assert!(parent.get_type_impl(&domain).is_some());
        assert!(parent.get_view_impl(&view).is_some());
        Ok(())
    }

    #[test]
    fn table_alteration_rekeys_collation_dependencies() -> testresult::TestResult {
        let table = FullName::with_schema("public", "items");
        let collation_name = FullName::with_schema("public", "locale_probe");
        let other = FullName::with_schema("other", "locale_probe");
        let parent = test_helpers::apply(
            collation_removal_context(),
            "CREATE TABLE public.items (keep text DEFAULT ('a' COLLATE public.locale_probe),
                     payload text COLLATE public.locale_probe);",
        )?
        .freeze();
        let collation =
            DependencyIdentity::collation(parent.collation_id(&collation_name).unwrap());
        let table_id = parent.get_table_impl(&table).unwrap().id();
        let payload = DependencyIdentity::TableColumn(table_id, "payload".into());
        let default = DependencyIdentity::ColumnDefault(table_id, "keep".into());
        let altered = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE public.items ADD COLUMN added text COLLATE other.locale_probe;
                 ALTER TABLE public.items RENAME COLUMN payload TO renamed;
                 ALTER TABLE public.items ALTER COLUMN keep SET DEFAULT ('b' COLLATE other.locale_probe);",
        )?;
        assert!(altered.problems().is_empty(), "{:?}", altered.problems());
        let renamed = DependencyIdentity::TableColumn(table_id, "renamed".into());
        let added = DependencyIdentity::TableColumn(table_id, "added".into());
        let other_collation = DependencyIdentity::collation(altered.collation_id(&other).unwrap());
        assert!(altered.dependency_targets(&payload).is_empty());
        assert_eq!(
            altered.dependency_targets(&renamed),
            std::slice::from_ref(&collation)
        );
        assert_eq!(
            altered.dependency_targets(&added),
            std::slice::from_ref(&other_collation)
        );
        assert_eq!(
            altered.dependency_targets(&default),
            std::slice::from_ref(&other_collation)
        );
        assert!(
            altered
                .registered_dependents(&collation)
                .iter()
                .all(|edge| { edge.dependent() != &payload && edge.dependent() != &default })
        );
        assert_eq!(
            parent.dependency_targets(&default),
            std::slice::from_ref(&collation)
        );

        assert_eq!(
            parent.dependency_targets(&payload),
            std::slice::from_ref(&collation)
        );
        Ok(())
    }

    #[test]
    fn extension_drop_handles_view_default_without_removing_view() -> testresult::TestResult {
        let view = FullName::with_schema("public", "payload_view");
        let other = FullName::with_schema("other", "locale_probe");
        // The default alone blocks RESTRICT. CASCADE can apply the existing
        // per-column default action while leaving the view definition in place.
        let with_default = test_helpers::apply(
            collation_removal_context(),
            "CREATE VIEW public.payload_view AS SELECT 'value' AS value;
                 CREATE EXTENSION defaults_probe;
                 ALTER EXTENSION defaults_probe ADD COLLATION other.locale_probe;
                 ALTER VIEW public.payload_view ALTER COLUMN value
                     SET DEFAULT ('fallback' COLLATE other.locale_probe);",
        )?;
        assert!(
            with_default.problems().is_empty(),
            "{:?}",
            with_default.problems()
        );
        let with_default = with_default.freeze();
        let other_collation =
            DependencyIdentity::collation(with_default.collation_id(&other).unwrap());
        let view_id = with_default.get_view_impl(&view).unwrap().id();
        let view_default = DependencyIdentity::ViewColumnDefault(view_id, "value".into());
        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(with_default.clone()),
            "DROP EXTENSION defaults_probe RESTRICT;",
        )?;
        assert_eq!(restricted.problems()[0].code(), "drop_extension_dependency");
        assert!(
            restricted
                .dependency_targets(&view_default)
                .contains(&other_collation)
        );
        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(with_default.clone()),
            "DROP EXTENSION defaults_probe CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        assert!(!cascaded.get_view_impl(&view).unwrap().is_materialized());
        assert!(
            cascaded
                .get_view_impl(&view)
                .unwrap()
                .column_defaults()
                .is_empty()
        );
        assert!(cascaded.dependency_targets(&view_default).is_empty());
        assert!(cascaded.collation_definition(&other).is_none());
        assert!(with_default.collation_definition(&other).is_some());
        assert!(
            with_default
                .dependency_targets(&view_default)
                .contains(&other_collation)
        );
        Ok(())
    }
}
