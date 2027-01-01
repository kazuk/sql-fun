use std::sync::Arc;

use crate::{
    ast::{Dialect, ObjectKind},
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
pub(super) struct DependentSchema(String);

impl DependencyRegistration {
    pub(crate) fn schema_removal(name: &str, kind: DependencyKind) -> Self {
        Self::new(
            DependencyIdentity::Schema(name.to_owned()),
            kind,
            Arc::new(DependentSchema(name.to_owned())),
        )
    }
}

impl CatalogDependent for DependentSchema {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member =
            OwnershipIdentity::named(ObjectKind::SCHEMA, &FullName::from_local_name(&self.0));
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        let key = FullName::from_local_name(&self.0)
            .to_sql(Dialect::postgres())
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        context.inner.catalog.schema_comments.insert(&key, None);
        context.inner.catalog.schemas.insert(&self.0, None);
        Ok(())
    }
}

#[cfg(test)]
mod test_schema_removal {
    use crate::{
        context::{
            ExtensionInfoRead, OwnershipInfoRead, ParseContext, SchemaFileContext, TableInfoRead,
            ViewInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::FullName,
        test_helpers,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    #[rstest::rstest]
    fn drop_schema_resets_metadata(
        #[values(false, true)] inherited: bool,
    ) -> testresult::TestResult {
        let original = postgres(
            r#"CREATE SCHEMA "a.b" AUTHORIZATION alice;
            GRANT USAGE ON SCHEMA "a.b" TO bob;
            COMMENT ON SCHEMA "a.b" IS 'old';"#,
        )?;
        assert_eq!(original.schema_comment("a.b"), Some("old"));
        let definition = original.schema_definition("a.b").unwrap();
        assert!(definition.owner().is_some());
        assert_eq!(definition.privilege_declarations().len(), 1);
        let layer = if inherited {
            child(original.freeze())
        } else {
            original
        };
        let removed = apply(layer, r#"DROP SCHEMA "a.b""#)?;
        assert!(removed.schema_definition("a.b").is_none());
        let fresh = apply(removed, r#"CREATE SCHEMA "a.b""#)?;
        let definition = fresh.schema_definition("a.b").unwrap();
        assert!(definition.owner().is_none());
        assert!(definition.privilege_declarations().is_empty());
        let frozen = fresh.freeze();
        assert_eq!(frozen.schema_comment("a.b"), None);
        let fresh = child(frozen);
        let updated = apply(fresh, r#"COMMENT ON SCHEMA "a.b" IS 'new'"#)?;
        assert_eq!(updated.freeze().schema_comment("a.b"), Some("new"));
        Ok(())
    }

    fn schema_contents(
        attach_first: bool,
    ) -> Result<SchemaFileContext, Box<dyn std::error::Error>> {
        use crate::test_helpers::{heavy, schema_postgres};
        let mut catalog = schema_postgres("CREATE EXTENSION bundle;
            CREATE SCHEMA app;
            CREATE FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
            CREATE FOREIGN TABLE public.remote_data (id integer) SERVER srv;
            CREATE FUNCTION public.lex(internal, internal, internal, internal) RETURNS internal AS 'dsimple_lexize' LANGUAGE internal;
            CREATE FUNCTION public.start_token(internal, int4) RETURNS internal AS 'prsd_start' LANGUAGE internal;
            CREATE FUNCTION public.next_token(internal, internal, internal) RETURNS internal AS 'prsd_nexttoken' LANGUAGE internal;
            CREATE FUNCTION public.end_token(internal) RETURNS void AS 'prsd_end' LANGUAGE internal;
            CREATE FUNCTION public.token_types(internal) RETURNS internal AS 'prsd_lextype' LANGUAGE internal;
            CREATE TEXT SEARCH TEMPLATE public.simple (LEXIZE = public.lex);", child(heavy::selected_root()?))?;
        if attach_first {
            catalog = apply(catalog, "ALTER EXTENSION bundle ADD SCHEMA app")?;
        }
        schema_postgres("CREATE FOREIGN TABLE app.remote_data (id integer) SERVER srv;
            CREATE TEXT SEARCH TEMPLATE app.simple (LEXIZE = public.lex);
            CREATE TEXT SEARCH DICTIONARY app.words (TEMPLATE = app.simple);
            CREATE TEXT SEARCH PARSER app.tokens (START = public.start_token, GETTOKEN = public.next_token,
                END = public.end_token, LEXTYPES = public.token_types);
            CREATE TEXT SEARCH CONFIGURATION app.config (PARSER = app.tokens);", catalog)
    }

    #[rstest::rstest]
    #[case::before(false)]
    // Commit 68e08eb3179eeb416229791f663b9952dd7208e8 removed the timed-out after case.
    fn schema_contents_have_one_removal_per_identity(
        #[case] attach_first: bool,
    ) -> testresult::TestResult {
        use crate::{
            context::{
                ForeignTableInfoRead, TextSearchConfigurationInfoRead,
                TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead,
                dependency::DependencyDropAnalysis,
            },
            test_helpers::graph,
        };

        let mut catalog = schema_contents(attach_first)?;
        let name = |local| FullName::with_schema("app", local);
        let table = name("remote_data");
        let template = name("simple");
        let dictionary = name("words");
        let parser = name("tokens");
        let config = name("config");
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let identities = [
            DependencyIdentity::ForeignTable(catalog.foreign_table(&table).unwrap().id()),
            DependencyIdentity::TextSearchTemplate(
                catalog.text_search_template(&template).unwrap().id(),
            ),
            DependencyIdentity::TextSearchDictionary(
                catalog.text_search_dictionary(&dictionary).unwrap().id(),
            ),
            DependencyIdentity::text_search_parser(
                catalog.text_search_parser(&parser).unwrap().id(),
            ),
            DependencyIdentity::TextSearchConfiguration(
                catalog.text_search_configuration(&config).unwrap().id(),
            ),
        ];
        let schema = DependencyIdentity::Schema("app".into());
        for identity in &identities {
            assert!(catalog.dependency_targets(identity).contains(&schema));
        }
        if !attach_first {
            catalog = apply(catalog, "ALTER EXTENSION bundle ADD SCHEMA app")?;
        }
        // Each object is reachable both through the schema and directly from the extension.
        let parent = apply(
            catalog,
            "ALTER EXTENSION bundle ADD FOREIGN TABLE app.remote_data;
            ALTER EXTENSION bundle ADD TEXT SEARCH TEMPLATE app.simple;
            ALTER EXTENSION bundle ADD TEXT SEARCH DICTIONARY app.words;
            ALTER EXTENSION bundle ADD TEXT SEARCH PARSER app.tokens;
            ALTER EXTENSION bundle ADD TEXT SEARCH CONFIGURATION app.config;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let before = graph(&parent, &identities);
        let layer = child(parent.clone());
        let owner = test_helpers::extension_identity(&parent, "bundle");
        let plan = DependencyDropAnalysis::default()
            .resolve(&layer, owner.clone(), true)?
            .unwrap();
        for identity in &identities {
            assert!(layer.dependency_targets(identity).contains(&owner));
            assert_eq!(
                plan.iter()
                    .filter(|edge| edge.dependent() == identity)
                    .count(),
                1
            );
        }
        let removed = apply(layer, "DROP EXTENSION bundle CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        for identity in &identities {
            assert!(removed.dependency_targets(identity).is_empty());
            assert!(removed.registered_dependents(identity).is_empty());
        }
        assert!(removed.foreign_table(&table).is_none());
        assert!(removed.text_search_template(&template).is_none());
        assert!(removed.text_search_dictionary(&dictionary).is_none());
        assert!(removed.text_search_parser(&parser).is_none());
        assert!(removed.text_search_configuration(&config).is_none());
        assert!(
            removed
                .foreign_table(&FullName::with_schema("public", "remote_data"))
                .is_some()
        );
        assert!(
            removed
                .text_search_template(&FullName::with_schema("public", "simple"))
                .is_some()
        );
        assert_eq!(graph(&parent, &identities), before);
        assert!(parent.foreign_table(&table).is_some());
        assert!(parent.text_search_template(&template).is_some());
        assert!(parent.text_search_dictionary(&dictionary).is_some());
        assert!(parent.text_search_parser(&parser).is_some());
        assert!(parent.text_search_configuration(&config).is_some());
        Ok(())
    }

    // Timed-out pinned_schema_rejects_the_entire_removal removed in c5f65e631d359fe4343fb5404d704cb77ec37c43.
    #[rstest::rstest]
    #[case::installation("CREATE EXTENSION guest WITH SCHEMA app")]
    #[case::ownership(
        "CREATE EXTENSION guest WITH SCHEMA public;
        CREATE TABLE app.guest_table (id integer);
        ALTER EXTENSION guest ADD TABLE app.guest_table"
    )]
    fn cascade_reaches_another_extension(#[case] guest: &str) -> testresult::TestResult {
        let owner = postgres(
            "CREATE EXTENSION host WITH SCHEMA public;
            CREATE SCHEMA app;
            ALTER EXTENSION host ADD SCHEMA app",
        )?;
        let installed = apply(owner, guest)?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let parent = installed.freeze();
        let rejected = apply(child(parent.clone()), "DROP EXTENSION host RESTRICT")?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        assert!(rejected.extension_exists("guest"));
        assert!(rejected.extension_exists("host"));
        assert!(rejected.schema_definition("app").is_some());
        let removed = apply(child(parent), "DROP EXTENSION host CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("guest"));
        assert!(!removed.extension_exists("host"));
        assert!(removed.schema_definition("app").is_none());
        Ok(())
    }

    #[test]
    fn schema_removal_preserves_frozen_parent_and_detachment() -> testresult::TestResult {
        let installed = postgres(
            "CREATE EXTENSION bundle;
            CREATE SCHEMA app;
            CREATE TABLE app.before_join (id integer);
            ALTER EXTENSION bundle ADD SCHEMA app;
            CREATE TABLE app.after_join (id integer);
            CREATE VIEW public.consumer AS SELECT id FROM app.before_join;
            CREATE TABLE public.survivor (id integer);",
        )?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let parent = installed.freeze();
        let schema = DependencyIdentity::Schema("app".into());
        let before = FullName::with_schema("app", "before_join");
        let table = DependencyIdentity::Table(parent.get_table_impl(&before).unwrap().id());
        let restricted = apply(child(parent.clone()), "DROP EXTENSION bundle")?;
        assert_eq!(restricted.problems()[0].code(), "drop_extension_dependency");
        assert!(restricted.dependency_targets(&table).contains(&schema));
        let detached = apply(
            child(parent.clone()),
            "ALTER EXTENSION bundle DROP SCHEMA app; DROP EXTENSION bundle",
        )?;
        assert!(detached.problems().is_empty());
        assert!(detached.dependency_targets(&table).contains(&schema));
        assert!(detached.get_table_impl(&before).is_some());
        let removed = apply(child(parent.clone()), "DROP EXTENSION bundle CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("bundle"));
        assert!(removed.schema_definition("app").is_none());
        assert!(removed.registered_dependents(&schema).is_empty());
        assert!(removed.dependency_targets(&table).is_empty());
        let fresh = apply(removed, "CREATE SCHEMA app")?;
        assert!(fresh.schema_definition("app").is_some());
        assert!(fresh.get_table_impl(&before).is_none());
        assert!(
            fresh
                .get_table_impl(&FullName::with_schema("app", "after_join"))
                .is_none()
        );
        assert!(
            fresh
                .get_view_impl(&FullName::with_schema("public", "consumer"))
                .is_none()
        );
        assert!(
            fresh
                .get_table_impl(&FullName::with_schema("public", "survivor"))
                .is_some()
        );
        assert!(parent.get_table_impl(&before).is_some());
        assert!(parent.extension_exists("bundle"));
        Ok(())
    }
}
