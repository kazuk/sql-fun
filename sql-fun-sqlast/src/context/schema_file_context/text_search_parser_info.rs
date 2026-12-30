//! Publish and remove parser definitions in layered schema catalogs.

use std::sync::Arc;

use crate::{
    catalog_objects::TextSearchParser,
    context::{
        ExtensionInfoRead, TextSearchParserDeletion, TextSearchParserInfoRead,
        TextSearchParserInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity, TextSearchParserDefinition,
        TextSearchParserId,
    },
};

impl TextSearchParserInfoRead for SchemaCatalog {
    fn text_search_parser(&self, name: &FullName) -> Option<&TextSearchParser> {
        self.text_search_parsers.get(name)
    }

    fn text_search_parser_by_id(&self, id: TextSearchParserId) -> Option<&TextSearchParser> {
        self.text_search_parsers.by_id(id)
    }

    fn deleted_text_search_parser(&self, name: &FullName) -> Option<TextSearchParserDeletion<'_>> {
        self.text_search_parsers.deleted(name)
    }
}

impl TextSearchParserInfoWrite for SchemaFileContext {
    fn register_text_search_parser(mut self, definition: &TextSearchParserDefinition) -> Self {
        let parser = TextSearchParser::from_definition(definition, &self);
        let name = parser.name();
        self.inner.catalog.text_search_parsers.insert(&parser);
        // Keep exact routine bindings in the analysis graph. PostgreSQL omits
        // physical rows for pinned objects, but routine identities here carry
        // no pinning metadata. Removing a parser never follows its prerequisites.
        let action = DependentTextSearchParser::registration(parser.id(), DependencyKind::Normal);
        for callback in parser.callbacks() {
            self.register_dependency(
                DependencyIdentity::Routine(Arc::new(callback.clone())),
                action.clone(),
            );
        }
        self.inner.catalog.register_namespace(name, action);
        self.record_extension_member(&OwnershipIdentity::text_search_parser(parser.id()));
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchParser(TextSearchParserId);

impl DependentTextSearchParser {
    pub(super) fn registration(
        id: TextSearchParserId,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::text_search_parser(id),
            kind,
            Arc::new(Self(id)),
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
        context
            .inner
            .catalog
            .text_search_parsers
            .remove(self.0, source.source_span())?;
        let member = OwnershipIdentity::text_search_parser(self.0);
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        catalog_objects::TextSearchParser,
        context::{
            BaseParseContext, ExtensionInfoRead, FrozenBaseContext, ParseContext,
            SchemaFileContext, TextSearchParserInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::{FullName, SchemaName},
        sem::{
            AnalysisError, OwnershipIdentity, PgBuiltInType, SemAst, TextSearchParserFailure,
            TypeReference,
        },
        test_helpers,
        test_helpers::{TestParseContext, apply_ownership_sql},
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
        Ok(test_helpers::apply(
            test_helpers::schema_creation_child(base.freeze()),
            include_str!("../../../../tests/sqlast-regressions/text-search-parsers.sql"),
        )?)
    }

    fn member_fixture() -> testresult::TestResult<FrozenBaseContext> {
        let context = test_helpers::apply(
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
        let context = test_helpers::apply(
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
        let baseline = parent.clone();
        let name = FullName::with_schema("public", "script_member");
        let id = parent.text_search_parser(&name).unwrap().id();
        let member = OwnershipIdentity::text_search_parser(id);
        let parser = DependencyIdentity::text_search_parser(id);
        let owner = test_helpers::extension_identity(&parent, "parsers");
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

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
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

        let child = test_helpers::apply(child, "DROP EXTENSION parsers CASCADE;")?;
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
        let baseline = parent.clone();
        let name = FullName::with_schema("public", "existing");
        let other = FullName::with_schema("other", "existing");
        let id = parent.text_search_parser(&name).unwrap().id();
        let parser = DependencyIdentity::text_search_parser(id);
        let other_parser =
            DependencyIdentity::text_search_parser(parent.text_search_parser(&other).unwrap().id());
        let member = OwnershipIdentity::text_search_parser(id);
        let owner = test_helpers::extension_identity(&parent, "parsers");
        let old_targets = callback_targets(&parent, &name);
        let child = test_helpers::schema_creation_child(parent.clone());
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

        let child = test_helpers::apply(child, drop_sql)?;
        assert_clean(&child);
        assert!(child.text_search_parser(&name).is_none());
        assert_eq!(child.extension_membership(&member), None);
        assert!(child.text_search_parser(&other).is_some());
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
        let child = test_helpers::apply(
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
        let replacement = child.text_search_parser(&name).unwrap().id();
        assert_ne!(replacement, id);
        assert!(child.text_search_parser_by_id(id).is_none());
        assert_eq!(
            child.extension_membership(&OwnershipIdentity::text_search_parser(replacement)),
            None
        );
        assert_callback_edges(
            &child,
            &DependencyIdentity::text_search_parser(replacement),
            &new_targets,
        );
        assert_old_callbacks_survive(&child, &parent, &name, &parser, &old_targets);
        assert_callback_edges(&child, &other_parser, &other_targets);
        assert_eq!(child.extension_membership(&member), None);
        assert!(child.text_search_parser(&other).is_some());
        assert!(child.text_search_parser(&name).is_some());
        assert_unchanged(&parent, &baseline);
        Ok(())
    }

    #[rstest::rstest]
    #[case("DROP SCHEMA moved CASCADE; CREATE SCHEMA moved;")]
    #[case("DROP EXTENSION parsers;")]
    fn renamed_parser_is_removed_by_its_schema_or_extension(
        #[case] removal: &str,
    ) -> testresult::TestResult {
        let declaration = format!("CREATE TEXT SEARCH PARSER original.tokens ({OPTIONS});");
        let parent = test_helpers::apply(
            callbacks()?,
            &format!(
                "CREATE SCHEMA original;
                 {declaration}
                 CREATE EXTENSION parsers;
                 ALTER EXTENSION parsers ADD TEXT SEARCH PARSER original.tokens;"
            ),
        )?;
        assert_clean(&parent);
        let parent = parent.freeze();
        let original = FullName::with_schema("original", "tokens");
        let moved = FullName::with_schema("moved", "tokens");
        let id = parent.text_search_parser(&original).unwrap().id();
        let member = OwnershipIdentity::text_search_parser(id);
        let parser = DependencyIdentity::text_search_parser(id);
        let callbacks = callback_targets(&parent, &original);
        let old_schema = DependencyIdentity::Schema("original".into());
        let new_schema = DependencyIdentity::Schema("moved".into());
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO intermediate; ALTER SCHEMA intermediate RENAME TO moved;",
        )?;
        assert_clean(&child);
        assert!(child.text_search_parser(&original).is_none());
        assert_eq!(child.text_search_parser(&moved).unwrap().id(), id);
        assert_eq!(child.text_search_parser_by_id(id).unwrap().name(), &moved);
        assert_eq!(child.extension_membership(&member), Some("parsers"));
        assert_eq!(callback_targets(&child, &moved), callbacks);
        let mut expected = parent.dependency_targets(&parser).to_vec();
        for target in &mut expected {
            if *target == old_schema {
                *target = new_schema.clone();
            }
        }
        let targets = child.dependency_targets(&parser);
        assert_eq!(targets.len(), expected.len());
        for target in &expected {
            assert!(targets.contains(target));
            assert!(
                child
                    .direct_dependents(target)
                    .iter()
                    .any(|edge| edge.dependent() == &parser)
            );
        }

        let removed = test_helpers::apply(child, removal)?;
        assert_clean(&removed);
        assert!(removed.text_search_parser(&moved).is_none());
        assert!(removed.text_search_parser_by_id(id).is_none());
        let deletion = removed.deleted_text_search_parser(&moved).unwrap();
        assert_eq!(deletion.definition().id(), id);
        assert!(deletion.source().is_some());
        assert_eq!(removed.extension_membership(&member), None);
        assert!(removed.direct_dependencies(&parser).is_empty());
        assert!(removed.direct_dependents(&parser).is_empty());
        for target in &expected {
            assert!(
                removed
                    .direct_dependents(target)
                    .iter()
                    .all(|edge| edge.dependent() != &parser)
            );
        }

        let removed = removed.freeze();
        let recreated = test_helpers::schema_creation_child(removed);
        assert_eq!(
            recreated
                .deleted_text_search_parser(&moved)
                .unwrap()
                .definition()
                .id(),
            id
        );
        let mut recreated = test_helpers::apply(
            recreated,
            &format!("CREATE TEXT SEARCH PARSER moved.tokens ({OPTIONS});"),
        )?;
        assert_clean(&recreated);
        let replacement = recreated.text_search_parser(&moved).unwrap().id();
        assert_ne!(replacement, id);
        assert_eq!(
            recreated.extension_membership(&OwnershipIdentity::text_search_parser(replacement)),
            None
        );
        assert!(recreated.text_search_parser_by_id(id).is_none());
        assert!(recreated.deleted_text_search_parser(&moved).is_none());
        assert!(recreated.direct_dependencies(&parser).is_empty());
        assert!(matches!(
            recreated.inner.catalog.text_search_parsers.remove(id, None),
            Err(AnalysisError::UnexpectedInput(_))
        ));
        assert_eq!(
            recreated.text_search_parser(&moved).unwrap().id(),
            replacement
        );

        assert_eq!(
            parent.text_search_parser_by_id(id).unwrap().name(),
            &original
        );
        assert_eq!(parent.extension_membership(&member), Some("parsers"));
        assert!(parent.dependency_targets(&parser).contains(&old_schema));
        assert_eq!(callback_targets(&parent, &original), callbacks);
        assert!(parent.text_search_parser(&moved).is_none());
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
        let baseline = parent.clone();
        let child = test_helpers::apply(test_helpers::schema_creation_child(parent.clone()), sql)?;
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
        let id = parser.text_search_parser_id().unwrap();
        let name = catalog.text_search_parser_by_id(id).unwrap().name();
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
            let script_member = FullName::with_schema("public", "script_member");
            let script_parser = DependencyIdentity::text_search_parser(
                parent.text_search_parser(&script_member).unwrap().id(),
            );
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
            .find_exact_function(routine.routine_name(), arguments)
            .unwrap();
        let actual = catalog
            .find_exact_function(routine.routine_name(), arguments)
            .unwrap();
        assert_eq!(actual.name(), expected.name());
        assert_eq!(actual.overload().ret_type(), expected.overload().ret_type());
    }

    fn assert_clean(context: &SchemaFileContext) {
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    fn assert_same_edges(
        catalog: &impl BaseParseContext,
        baseline: &impl BaseParseContext,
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
            let callbacks = |definition: &TextSearchParser| {
                (
                    definition.id(),
                    definition.callbacks().cloned().collect::<Vec<_>>(),
                )
            };
            assert_eq!(
                catalog.text_search_parser(&name).map(callbacks),
                baseline.text_search_parser(&name).map(callbacks)
            );
            if let Some(parser) = baseline.text_search_parser(&name) {
                let member = OwnershipIdentity::text_search_parser(parser.id());
                assert_eq!(
                    catalog.extension_membership(&member),
                    baseline.extension_membership(&member)
                );
                assert_same_edges(
                    catalog,
                    baseline,
                    &DependencyIdentity::text_search_parser(parser.id()),
                );
                for callback in parser.callbacks() {
                    assert_same_routine(catalog, baseline, callback);
                    let identity = DependencyIdentity::Routine(callback.clone().into());
                    assert_same_edges(catalog, baseline, &identity);
                }
            }
        }
        for name in ["parsers", "another_extension"] {
            assert_eq!(
                catalog.extension_exists(name),
                baseline.extension_exists(name)
            );
            assert_same_edges(
                catalog,
                baseline,
                &test_helpers::extension_identity(catalog, name),
            );
        }
    }

    #[rstest::rstest]
    #[case(false)]
    #[case(true)]
    fn rejected_declaration_inside_extension_keeps_binding_outcomes_and_publishes_nothing(
        #[case] suppress_diagnostics: bool,
    ) -> testresult::TestResult {
        let mut context = callbacks()?;
        let before = context.problems().len();
        let existing = FullName::with_schema("public", "existing");
        let callbacks = callback_targets(&context, &existing);
        if suppress_diagnostics {
            context.begin_parameter_type_analysis();
        }
        context.enter_extension_script("parsers", Some("public"));
        let baseline = context.catalog().clone();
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
        assert!(context.text_search_parser(&name).is_none());
        for callback in callbacks {
            assert_eq!(
                context.direct_dependents(&callback),
                baseline.direct_dependents(&callback)
            );
        }
        let owner = test_helpers::extension_identity(&context, "parsers");
        assert_same_edges(&context, &baseline, &owner);

        let context = test_helpers::apply(
            context,
            &format!("CREATE TEXT SEARCH PARSER invalid ({OPTIONS});"),
        )?;
        let member =
            OwnershipIdentity::text_search_parser(context.text_search_parser(&name).unwrap().id());
        assert_eq!(context.extension_membership(&member), Some("parsers"));
        Ok(())
    }
}
