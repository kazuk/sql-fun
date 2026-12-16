//! Publish and remove parser definitions in layered schema catalogs.

use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, TextSearchParserInfoRead, TextSearchParserInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity, TextSearchParserDefinition,
    },
};

impl TextSearchParserInfoRead for SchemaCatalog {
    fn text_search_parser(&self, name: &FullName) -> Option<&TextSearchParserDefinition> {
        match self.text_search_parsers.get(name) {
            Some(local) => local.as_ref(),
            None => self.base.text_search_parser(name),
        }
    }
}

impl TextSearchParserInfoWrite for SchemaFileContext {
    fn register_text_search_parser(mut self, definition: &TextSearchParserDefinition) -> Self {
        let name = definition.name();
        self.inner
            .catalog
            .text_search_parsers
            .insert(name.clone(), Some(definition.clone()));
        // Keep exact routine bindings in the analysis graph. PostgreSQL omits
        // physical rows for pinned objects, but routine identities here carry
        // no pinning metadata. Removing a parser never follows its prerequisites.
        let action = DependentTextSearchParser::registration(name, DependencyKind::Normal);
        for callback in definition.callbacks() {
            self.register_dependency(
                DependencyIdentity::Routine(Arc::new(callback.clone())),
                action.clone(),
            );
        }
        self.inner.catalog.register_namespace(name, action);
        self.record_named_extension_member(ObjectKind::TEXT_SEARCH_PARSER, name);
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchParser(FullName);

impl DependentTextSearchParser {
    pub(super) fn registration(name: &FullName, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::TextSearchParser(name.clone()),
            kind,
            Arc::new(Self(name.clone())),
        )
    }
}

impl CatalogDependent for DependentTextSearchParser {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &self.0);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_parsers
            .insert(self.0.clone(), None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, FrozenBaseContext, NamedCatalogKind, ParseContext,
            SchemaFileContext, TextSearchParserInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::{FullName, SchemaName},
        sem::{
            OwnershipIdentity, PgBuiltInType, SemAst, TextSearchParserDefinition,
            TextSearchParserFailure, TypeReference,
        },
        test_helpers::{TestParseContext, ownership::apply_ownership_sql, schema_creation},
    };

    const OPTIONS: &str =
        "START = parser_start, GETTOKEN = parser_token, END = parser_end, LEXTYPES = parser_types";

    fn callbacks() -> testresult::TestResult<SchemaFileContext> {
        let mut base = TestParseContext::default();
        base.set_search_path(&[SchemaName::from("public")]);
        for name in ["internal", "void", "int4", "int8", "tsquery"] {
            base.setup_type(TypeReference::concrete_type_ref(
                &FullName::with_schema("pg_catalog", name),
                false,
            ));
        }
        Ok(schema_creation::apply(
            schema_creation::child(base.freeze()),
            include_str!("../../../../tests/sqlast-regressions/text-search-parsers.sql"),
        )?)
    }

    fn member_fixture() -> testresult::TestResult<FrozenBaseContext> {
        let context = schema_creation::apply(
            callbacks()?,
            &format!(
                "CREATE SCHEMA other;
                 CREATE TEXT SEARCH PARSER other.existing ({OPTIONS}, HEADLINE = parser_headline);
                 CREATE EXTENSION parsers;
                 CREATE EXTENSION another_extension;
                 ALTER EXTENSION parsers ADD TEXT SEARCH PARSER existing;"
            ),
        )?;
        let mut context = context;
        context.enter_extension_script("parsers", Some("public"));
        let context = schema_creation::apply(
            context,
            &format!(
                "CREATE TEXT SEARCH PARSER public.script_member ({OPTIONS}, HEADLINE = parser_headline);"
            ),
        )?;
        assert_clean(&context);
        Ok(context.freeze())
    }

    #[test]
    fn detaching_an_inherited_member_keeps_its_ordinary_dependencies() -> testresult::TestResult {
        let parent = member_fixture()?;
        let baseline = member_fixture()?;
        let name = FullName::with_schema("public", "script_member");
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &name);
        let parser = DependencyIdentity::TextSearchParser(name.clone());
        let owner = DependencyIdentity::Extension("parsers".into());
        let callbacks = callback_targets(&parent, &name);
        assert_eq!(callbacks.len(), 5);
        assert_eq!(parent.extension_membership(&member), Some("parsers"));
        assert!(
            parent
                .direct_dependencies(&parser)
                .iter()
                .any(|edge| edge.target() == &owner
                    && edge.kind() == DependencyKind::ExtensionMember)
        );
        assert!(parent.direct_dependents(&parser).iter().any(
            |edge| edge.dependent() == &owner && edge.kind() == DependencyKind::ExtensionOwner
        ));

        let child = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "ALTER EXTENSION parsers DROP TEXT SEARCH PARSER script_member;",
        )?;
        assert_clean(&child);
        assert_eq!(child.extension_membership(&member), None);
        assert!(child.extension_exists("parsers"));
        assert!(!child.dependency_targets(&owner).contains(&parser));
        assert!(
            child
                .direct_dependents(&owner)
                .iter()
                .all(|edge| edge.dependent() != &parser)
        );
        assert_eq!(callback_targets(&child, &name), callbacks);
        assert_callback_edges(&child, &parser, &callbacks);

        let child = schema_creation::apply(child, "DROP EXTENSION parsers CASCADE;")?;
        assert_clean(&child);
        assert!(!child.extension_exists("parsers"));
        assert_eq!(callback_targets(&child, &name), callbacks);
        assert_callback_edges(&child, &parser, &callbacks);
        assert_unchanged(&parent, &baseline);
        Ok(())
    }

    #[rstest::rstest]
    #[case("DROP EXTENSION parsers RESTRICT;")]
    #[case("DROP EXTENSION parsers CASCADE;")]
    fn owner_removal_masks_parser_and_recreation_replaces_all_edges(
        #[case] drop_sql: &str,
    ) -> testresult::TestResult {
        let parent = member_fixture()?;
        let baseline = member_fixture()?;
        let name = FullName::with_schema("public", "existing");
        let other = FullName::with_schema("other", "existing");
        let parser = DependencyIdentity::TextSearchParser(name.clone());
        let other_parser = DependencyIdentity::TextSearchParser(other.clone());
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &name);
        let owner = DependencyIdentity::Extension("parsers".into());
        let old_targets = callback_targets(&parent, &name);
        let child = schema_creation::child(parent.clone());
        let start = parent
            .text_search_parser(&name)
            .unwrap()
            .callbacks()
            .next()
            .unwrap();
        assert!(
            start.arguments().unwrap()[1]
                .as_ref()
                .unwrap()
                .same_catalog_type(&PgBuiltInType::int4(), &child)
        );

        let child = schema_creation::apply(child, drop_sql)?;
        assert_clean(&child);
        assert!(child.text_search_parser(&name).is_none());
        assert_eq!(child.extension_membership(&member), None);
        assert_eq!(
            visible_parsers(&child, &parent),
            std::slice::from_ref(&other)
        );
        for removed in [&parser, &owner] {
            assert!(child.dependency_targets(removed).is_empty());
            assert!(child.direct_dependencies(removed).is_empty());
            assert!(child.direct_dependents(removed).is_empty());
        }
        assert_old_callbacks_survive(&child, &parent, &name, &parser, &old_targets);
        let other_targets = callback_targets(&child, &other);
        assert_eq!(other_targets, callback_targets(&parent, &other));
        assert_callback_edges(&child, &other_parser, &other_targets);

        let fixture = include_str!("../../../../tests/sqlast-regressions/text-search-parsers.sql");
        let (functions, _) = fixture.split_once("CREATE TEXT SEARCH PARSER").unwrap();
        let child = schema_creation::apply(
            child,
            &format!(
                "{} CREATE TEXT SEARCH PARSER public.existing (START = parser_start, {}, HEADLINE = replacement_headline);",
                functions.replace("public.parser_", "public.replacement_"),
                OPTIONS.replace("parser_", "replacement_")
            ),
        )?;
        assert_clean(&child);
        let new_targets = callback_targets(&child, &name);
        assert_eq!(new_targets.len(), 5);
        assert!(
            new_targets
                .iter()
                .all(|target| !old_targets.contains(target))
        );
        assert_callback_edges(&child, &parser, &new_targets);
        assert_old_callbacks_survive(&child, &parent, &name, &parser, &old_targets);
        assert_callback_edges(&child, &other_parser, &other_targets);
        assert_eq!(child.extension_membership(&member), None);
        assert_eq!(visible_parsers(&child, &parent), [other, name.clone()]);
        assert_unchanged(&parent, &baseline);
        Ok(())
    }

    #[rstest::rstest]
    #[case("ALTER EXTENSION parsers ADD TEXT SEARCH PARSER public.missing;")]
    #[case("ALTER EXTENSION parsers ADD TEXT SEARCH PARSER public.existing;")]
    #[case("ALTER EXTENSION another_extension DROP TEXT SEARCH PARSER public.existing;")]
    fn rejected_membership_keeps_definitions_and_edges(
        #[case] sql: &str,
    ) -> testresult::TestResult {
        let parent = member_fixture()?;
        let baseline = member_fixture()?;
        let child = schema_creation::apply(schema_creation::child(parent.clone()), sql)?;
        assert_eq!(child.problems().len(), 1, "{:?}", child.problems());
        assert_unchanged(&child, &baseline);
        assert_unchanged(&parent, &baseline);
        Ok(())
    }

    fn callback_targets(
        catalog: &impl BaseParseContext,
        name: &FullName,
    ) -> Vec<DependencyIdentity> {
        catalog
            .text_search_parser(name)
            .unwrap()
            .callbacks()
            .map(|callback| DependencyIdentity::Routine(callback.clone().into()))
            .collect()
    }

    fn assert_callback_edges(
        catalog: &impl BaseParseContext,
        parser: &DependencyIdentity,
        callbacks: &[DependencyIdentity],
    ) {
        let DependencyIdentity::TextSearchParser(name) = parser else {
            unreachable!()
        };
        let mut expected = callbacks.to_vec();
        expected.push(DependencyIdentity::Schema(
            name.schema().unwrap().as_str().into(),
        ));
        assert_eq!(catalog.dependency_targets(parser), expected);
        let edges = catalog.direct_dependencies(parser);
        assert_eq!(edges.len(), expected.len());
        for edge in edges {
            assert_eq!(edge.kind(), DependencyKind::Normal);
            assert!(catalog.direct_dependents(edge.target()).contains(&edge));
        }
        assert!(catalog.direct_dependents(parser).is_empty());
    }

    fn assert_old_callbacks_survive(
        catalog: &impl BaseParseContext,
        parent: &FrozenBaseContext,
        name: &FullName,
        parser: &DependencyIdentity,
        old_targets: &[DependencyIdentity],
    ) {
        for (target, routine) in old_targets
            .iter()
            .zip(parent.text_search_parser(name).unwrap().callbacks())
        {
            assert_same_routine(catalog, parent, routine);
            assert_eq!(
                catalog.dependency_targets(target),
                parent.dependency_targets(target)
            );
            assert_eq!(
                catalog.direct_dependencies(target),
                parent.direct_dependencies(target)
            );
            let script_parser = DependencyIdentity::TextSearchParser(FullName::with_schema(
                "public",
                "script_member",
            ));
            let expected = parent
                .direct_dependents(target)
                .into_iter()
                .filter(|edge| edge.dependent() != parser && edge.dependent() != &script_parser)
                .collect::<Vec<_>>();
            assert_eq!(catalog.direct_dependents(target), expected);
        }
    }

    fn assert_same_routine(
        catalog: &impl BaseParseContext,
        baseline: &FrozenBaseContext,
        routine: &OwnershipIdentity,
    ) {
        let arguments = routine.arguments().unwrap();
        let expected = baseline
            .find_exact_function(routine.name(), arguments)
            .unwrap();
        let actual = catalog
            .find_exact_function(routine.name(), arguments)
            .unwrap();
        assert_eq!(actual.name(), expected.name());
        assert_eq!(actual.overload().ret_type(), expected.overload().ret_type());
    }

    fn assert_clean(context: &SchemaFileContext) {
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    fn assert_same_edges(
        catalog: &impl BaseParseContext,
        baseline: &FrozenBaseContext,
        identity: &DependencyIdentity,
    ) {
        assert_eq!(
            catalog.dependency_targets(identity),
            baseline.dependency_targets(identity)
        );
        assert_eq!(
            catalog.direct_dependencies(identity),
            baseline.direct_dependencies(identity)
        );
        assert_eq!(
            catalog.direct_dependents(identity),
            baseline.direct_dependents(identity)
        );
    }

    fn assert_unchanged(catalog: &impl BaseParseContext, baseline: &FrozenBaseContext) {
        for name in [
            FullName::with_schema("public", "existing"),
            FullName::with_schema("public", "script_member"),
            FullName::with_schema("other", "existing"),
            FullName::with_schema("public", "missing"),
        ] {
            let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &name);
            assert_eq!(
                catalog.extension_membership(&member),
                baseline.extension_membership(&member)
            );
            let callbacks = |definition: &TextSearchParserDefinition| {
                definition.callbacks().cloned().collect::<Vec<_>>()
            };
            assert_eq!(
                catalog.text_search_parser(&name).map(callbacks),
                baseline.text_search_parser(&name).map(callbacks)
            );
            if let Some(definition) = baseline.text_search_parser(&name) {
                for callback in definition.callbacks() {
                    assert_same_routine(catalog, baseline, callback);
                    let identity = DependencyIdentity::Routine(callback.clone().into());
                    assert_same_edges(catalog, baseline, &identity);
                }
            }
            assert_same_edges(
                catalog,
                baseline,
                &DependencyIdentity::TextSearchParser(name),
            );
        }
        for name in ["parsers", "another_extension"] {
            assert_eq!(
                catalog.extension_exists(name),
                baseline.extension_exists(name)
            );
            assert_same_edges(
                catalog,
                baseline,
                &DependencyIdentity::Extension(name.into()),
            );
        }
    }

    fn visible_parsers(
        child: &impl BaseParseContext,
        parent: &impl BaseParseContext,
    ) -> Vec<FullName> {
        let mut names = Vec::new();
        for layer in [child as &dyn BaseParseContext, parent] {
            layer.local_named_objects(&mut |kind, name| {
                if matches!(kind, NamedCatalogKind::TextSearchParser)
                    && child
                        .text_search_parser(name)
                        .zip(layer.text_search_parser(name))
                        .is_some_and(|(effective, local)| std::ptr::eq(effective, local))
                {
                    names.push(name.clone());
                }
            });
        }
        names.sort_by_cached_key(ToString::to_string);
        names
    }

    #[rstest::rstest]
    #[case(false)]
    #[case(true)]
    fn rejected_declaration_inside_extension_keeps_binding_outcomes_and_publishes_nothing(
        #[case] suppress_diagnostics: bool,
    ) -> testresult::TestResult {
        let mut context = callbacks()?;
        let before = context.problems().len();
        if suppress_diagnostics {
            context.begin_parameter_type_analysis();
        }
        context.enter_extension_script("parsers", Some("public"));
        let result = apply_ownership_sql(
            context,
            &format!(
                "CREATE TEXT SEARCH PARSER invalid ({});",
                OPTIONS.replace(
                    "START = parser_start",
                    "START = missing, START = parser_start"
                )
            ),
        )?;
        let SemAst::CreateTextSearchParser(statement) = result.ast() else {
            panic!("expected a text search parser");
        };
        assert_eq!(
            statement.applicability().as_ref().unwrap_err(),
            &TextSearchParserFailure::MissingCallback
        );
        assert!(statement.options()[1].resolved().is_some());
        let mut context = result.into_context();
        if suppress_diagnostics {
            assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        }
        assert_eq!(
            context.problems().len(),
            before + usize::from(!suppress_diagnostics)
        );
        let name = FullName::with_schema("public", "invalid");
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &name);
        let parser = DependencyIdentity::TextSearchParser(name.clone());
        assert!(context.text_search_parser(&name).is_none());
        assert_eq!(context.extension_membership(&member), None);
        assert!(context.direct_dependencies(&parser).is_empty());
        assert!(context.direct_dependents(&parser).is_empty());

        let context = schema_creation::apply(
            context,
            &format!("CREATE TEXT SEARCH PARSER invalid ({OPTIONS});"),
        )?;
        assert!(context.text_search_parser(&name).is_some());
        assert_eq!(context.extension_membership(&member), Some("parsers"));
        Ok(())
    }
}
