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
    sem::{AnalysisError, ExtensionMembershipChange, OwnershipIdentity},
};

#[derive(Debug)]
pub struct DependentAccessMethod(String);

impl DependentAccessMethod {
    pub fn registration(name: &str, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::AccessMethod(name.to_owned()),
            kind,
            Arc::new(Self(name.to_owned())),
        )
    }
}

impl CatalogDependent for DependentAccessMethod {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(
            ObjectKind::ACCESS_METHOD,
            &FullName::from_local_name(&self.0),
        );
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .access_methods
            .remove(&self.0, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod test_access_method_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            AccessMethodInfoRead, ConflictInfoRead, ExtensionInfoRead, IndexInfoRead,
            ObjectInfoRead, OperatorFamilyInfoRead, ParseContext, SearchPathWrite, TableInfoRead,
            ViewInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::{FullName, SchemaName},
        sem::{AccessMethodKind, OperatorFamilyKey, OwnershipIdentity, PgBuiltInType},
        test_helpers,
        test_helpers::{Masters, apply, postgres, schema_creation_child as child},
    };

    #[test]
    fn cascade_removes_inherited_method_and_users_after_restrict_rejects() -> testresult::TestResult
    {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut catalog = child(builtin.freeze());
        catalog.set_search_path(&[SchemaName::from("public")]);
        let mut catalog = apply(
            catalog,
            "CREATE ACCESS METHOD \"Table Method\" TYPE TABLE HANDLER heap_tableam_handler;",
        )?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            "CREATE ACCESS METHOD index_method TYPE INDEX HANDLER hashhandler;",
        )?
        .freeze();
        let parent = apply(
        child(installed),
        "ALTER EXTENSION method_probe ADD ACCESS METHOD \"Table Method\";
             CREATE TABLE public.method_table (id integer) USING \"Table Method\";
             CREATE TABLE public.kept_table (id integer PRIMARY KEY);
             CREATE FUNCTION method_matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = method_matches);
             CREATE OPERATOR FAMILY public.method_family USING index_method;
             CREATE OPERATOR CLASS public.method_class DEFAULT FOR TYPE integer USING index_method
                 FAMILY public.method_family AS OPERATOR 1 === (integer, integer);
             CREATE INDEX method_index ON public.kept_table USING index_method (id);",
    )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let table = FullName::with_schema("public", "method_table");
        let kept = FullName::with_schema("public", "kept_table");
        let index = FullName::with_schema("public", "method_index");
        let family = OperatorFamilyKey::new(
            FullName::with_schema("public", "method_family"),
            "index_method",
        );
        let class = FullName::with_schema("public", "method_class");
        let selected = DependencyIdentity::operator_class(&parent, &class, "index_method");
        let index_id = DependencyIdentity::Index(parent.get_index_impl(&index).unwrap().id());
        assert!(parent.dependency_targets(&index_id).contains(&selected));
        let member = OwnershipIdentity::named(
            ObjectKind::ACCESS_METHOD,
            &FullName::from_local_name("Table Method"),
        );

        let rejected = apply(
            child(parent.clone()),
            "DROP EXTENSION method_probe RESTRICT",
        )?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        assert_eq!(rejected.extension_membership(&member), Some("method_probe"));
        assert!(rejected.get_table_impl(&table).is_some());
        assert!(rejected.get_index_impl(&index).is_some());

        let removed = apply(child(parent.clone()), "DROP EXTENSION method_probe CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.access_method("Table Method").is_none());
        assert!(removed.access_method("index_method").is_none());
        assert!(removed.get_table_impl(&table).is_none());
        assert!(removed.get_table_impl(&kept).is_some());
        assert!(removed.get_index_impl(&index).is_none());
        assert!(removed.operator_family(&family).is_none());
        assert!(
            removed
                .operator_class_definition(&class, "index_method")
                .is_none()
        );
        assert_eq!(removed.extension_membership(&member), None);
        assert_eq!(parent.extension_membership(&member), Some("method_probe"));
        assert!(parent.get_index_impl(&index).is_some());

        let method = DependencyIdentity::AccessMethod("Table Method".into());
        let extension = test_helpers::extension_identity(&parent, "method_probe");
        let table_id = DependencyIdentity::Table(parent.get_table_impl(&table).unwrap().id());
        assert!(!parent.direct_dependencies(&method).is_empty());
        assert_eq!(parent.direct_dependents(&method).len(), 2);
        for identity in [
            &method,
            &extension,
            &table_id,
            &DependencyIdentity::Index(parent.get_index_impl(&index).unwrap().id()),
        ] {
            assert!(removed.direct_dependencies(identity).is_empty());
            assert!(removed.direct_dependents(identity).is_empty());
        }
        assert_eq!(
            removed
                .get_table_impl(&kept)
                .unwrap()
                .primary_key_columns()
                .len(),
            1
        );

        let old_handler = DependencyIdentity::opaque(&["heap_tableam_handler".into()]);
        let new_handler = DependencyIdentity::opaque(&["bthandler".into()]);
        let removed = removed.freeze();
        let inherited_removal = child(removed);
        assert!(inherited_removal.access_method("Table Method").is_none());
        let (dropped, deletion) = inherited_removal
            .inner
            .catalog
            .access_methods
            .deleted("Table Method")
            .expect("inherited removal retains its tombstone");
        assert_eq!(dropped.kind(), AccessMethodKind::Table);
        assert_eq!(dropped.handler(), &["heap_tableam_handler"]);
        assert!(deletion.is_some());

        for recreated in [
            apply(
                inherited_removal,
                r#"CREATE ACCESS METHOD "Table Method" TYPE INDEX HANDLER bthandler;"#,
            )?,
            apply(
                child(parent.clone()),
                r#"DROP EXTENSION method_probe CASCADE;
                   CREATE ACCESS METHOD "Table Method" TYPE INDEX HANDLER bthandler;"#,
            )?,
        ] {
            assert!(
                recreated.problems().is_empty(),
                "{:?}",
                recreated.problems()
            );
            let definition = recreated.access_method("Table Method").unwrap();
            assert_eq!(definition.kind(), AccessMethodKind::Index);
            assert_eq!(definition.handler(), &["bthandler"]);
            assert!(
                recreated
                    .inner
                    .catalog
                    .access_methods
                    .deleted("Table Method")
                    .is_none()
            );

            let history = recreated.extension_membership_history(&member);
            assert_eq!(history.len(), 2);
            assert!(history[0].is_add());
            assert!(!history[1].is_add());
            for change in history {
                assert_eq!(change.extension(), "method_probe");
            }
            assert_eq!(recreated.extension_membership(&member), None);
            assert_eq!(
                recreated.dependency_targets(&method),
                std::slice::from_ref(&new_handler)
            );
            assert!(recreated.registered_dependents(&extension).is_empty());
            assert!(recreated.registered_dependents(&old_handler).is_empty());
            assert!(recreated.direct_dependents(&method).is_empty());
            assert_eq!(recreated.access_method_can_exclude("Table Method"), None);

            let wrong_kind = apply(
                recreated,
                r#"CREATE TABLE public.wrong_kind (id integer) USING "Table Method";"#,
            )?;
            assert_eq!(wrong_kind.problems()[0].code(), "query_analysis");
            assert!(
                wrong_kind
                    .get_table_impl(&FullName::with_schema("public", "wrong_kind"))
                    .is_none()
            );
        }

        let sibling = child(parent.clone()).freeze();
        for unchanged in [&parent, &sibling] {
            assert_eq!(
                unchanged.access_method("Table Method").unwrap().handler(),
                &["heap_tableam_handler"]
            );
            assert_eq!(
                unchanged.extension_membership(&member),
                Some("method_probe")
            );
            assert_eq!(unchanged.extension_membership_history(&member).len(), 1);
            assert!(unchanged.dependency_targets(&method).contains(&old_handler));
            assert!(unchanged.dependency_targets(&method).contains(&extension));
            assert_eq!(unchanged.direct_dependents(&method).len(), 2);
        }
        Ok(())
    }

    #[test]
    fn explicit_using_does_not_publish_tables_after_method_removal() -> testresult::TestResult {
        let mut catalog = postgres("")?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            r#"CREATE ACCESS METHOD "Table Method" TYPE TABLE HANDLER heap_tableam_handler;"#,
        )?
        .freeze();
        let removed = apply(child(installed), "DROP EXTENSION method_probe CASCADE;")?;
        assert!(removed.problems().is_empty());
        let removed = removed.freeze();
        let rejected = apply(
            child(removed.clone()),
            r#"CREATE TABLE public.rejected_table (id integer) USING "Table Method";
               CREATE TABLE public.rejected_ctas USING "Table Method" AS SELECT 1 AS id;
               CREATE MATERIALIZED VIEW public.rejected_view USING "Table Method" AS SELECT 1 AS id;"#,
        )?;
        assert_eq!(rejected.problems().len(), 3);
        assert!(
            rejected
                .problems()
                .iter()
                .all(|problem| problem.code() == "query_analysis")
        );
        for name in ["rejected_table", "rejected_ctas", "rejected_view"] {
            assert!(
                rejected
                    .object_kind(&FullName::with_schema("public", name))
                    .is_none()
            );
        }

        Ok(())
    }

    #[test]
    fn materialized_view_keeps_method_dependency_after_owner_change() -> testresult::TestResult {
        let mut catalog = postgres("")?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            "CREATE ACCESS METHOD view_method TYPE TABLE HANDLER heap_tableam_handler;",
        )?
        .freeze();
        let catalog = apply(
            child(installed),
            "CREATE MATERIALIZED VIEW public.method_view USING view_method AS SELECT 1 AS id;",
        )?
        .freeze();
        let updated = apply(
            child(catalog),
            "ALTER MATERIALIZED VIEW public.method_view OWNER TO alice;",
        )?;
        assert!(updated.problems().is_empty(), "{:?}", updated.problems());
        let name = FullName::with_schema("public", "method_view");
        let view = updated.get_view_impl(&name).unwrap();
        assert!(view.owner().is_some());
        let identity = DependencyIdentity::View(view.id());
        let method = DependencyIdentity::AccessMethod("view_method".into());
        assert!(updated.dependency_targets(&identity).contains(&method));
        let rejected = apply(updated, "DROP EXTENSION method_probe RESTRICT;")?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        let removed = apply(
            child(rejected.freeze()),
            "DROP EXTENSION method_probe CASCADE;",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.get_view_impl(&name).is_none());
        assert!(removed.direct_dependencies(&identity).is_empty());
        assert!(removed.direct_dependents(&method).is_empty());
        Ok(())
    }

    #[test]
    fn detaching_method_preserves_its_users_in_indirect_extension_drop() -> testresult::TestResult {
        let mut catalog = postgres("CREATE TABLE public.extension_root (id serial)")?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            "CREATE ACCESS METHOD kept_method TYPE TABLE HANDLER heap_tableam_handler;
            CREATE ACCESS METHOD removed_method TYPE TABLE HANDLER heap_tableam_handler;",
        )?
        .freeze();
        let result = apply(
            child(installed),
            "ALTER EXTENSION method_probe ADD SEQUENCE public.extension_root_id_seq;
             ALTER EXTENSION method_probe DROP ACCESS METHOD kept_method;
             CREATE TABLE public.kept_method_user (id integer) USING kept_method;
             CREATE TABLE public.removed_method_user (id integer) USING removed_method;
             DROP TABLE public.extension_root CASCADE;",
        )?;
        assert!(result.problems().is_empty(), "{:?}", result.problems());
        assert!(result.access_method("kept_method").is_some());
        assert!(result.access_method("removed_method").is_none());
        let handler = DependencyIdentity::opaque(&["heap_tableam_handler".into()]);
        let edges = result.registered_dependents(&handler);
        assert_eq!(edges.len(), 1);
        assert_eq!(
            edges[0].dependent(),
            &DependencyIdentity::AccessMethod("kept_method".into())
        );
        assert!(
            result
                .get_table_impl(&FullName::with_schema("public", "kept_method_user"))
                .is_some()
        );
        assert!(
            result
                .get_table_impl(&FullName::with_schema("public", "removed_method_user"))
                .is_none()
        );
        Ok(())
    }
}
