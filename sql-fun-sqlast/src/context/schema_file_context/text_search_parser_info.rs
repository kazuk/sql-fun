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
        let action = DependentTextSearchParser::registration(name, DependencyKind::Normal);
        for callback in definition.callbacks() {
            self.register_dependency(
                DependencyIdentity::Routine(Arc::new(callback.clone())),
                action.clone(),
            );
        }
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
            BaseParseContext, ExtensionInfoRead, FunctionInfoRead, NamedCatalogKind, ParseContext,
            SchemaFileContext, TextSearchParserInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::{FullName, SchemaName},
        sem::{OwnershipIdentity, PgBuiltInType, SemAst, TextSearchParserFailure, TypeReference},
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

    #[test]
    fn detaching_an_inherited_member_keeps_its_ordinary_dependencies() -> testresult::TestResult {
        let mut install = callbacks()?;
        assert!(install.problems().is_empty(), "{:?}", install.problems());
        install.enter_extension_script("parsers", Some("public"));
        let parent = schema_creation::apply(
            install,
            &format!(
                "CREATE TEXT SEARCH PARSER public.member ({OPTIONS}, HEADLINE = parser_headline);"
            ),
        )?
        .freeze();
        let name = FullName::with_schema("public", "member");
        let parser = DependencyIdentity::TextSearchParser(name.clone());
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &name);
        let owner = DependencyIdentity::Extension("parsers".into());
        assert_eq!(parent.extension_membership(&member), Some("parsers"));
        let sources = parent.direct_dependencies(&parser);
        assert_eq!(
            sources
                .iter()
                .filter(|edge| edge.kind() == DependencyKind::Normal)
                .count(),
            5
        );
        assert!(
            sources
                .iter()
                .any(|edge| edge.target() == &owner
                    && edge.kind() == DependencyKind::ExtensionMember)
        );
        assert!(parent.direct_dependents(&parser).iter().any(
            |edge| edge.dependent() == &owner && edge.kind() == DependencyKind::ExtensionOwner
        ));

        let child = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "ALTER EXTENSION parsers DROP TEXT SEARCH PARSER member; DROP EXTENSION parsers CASCADE;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(child.extension_membership(&member), None);
        assert!(child.text_search_parser(&name).is_some());
        assert!(!child.extension_exists("parsers"));
        assert_eq!(
            child.direct_dependencies(&parser),
            sources
                .into_iter()
                .filter(|edge| edge.kind() == DependencyKind::Normal)
                .collect::<Vec<_>>()
        );
        assert!(child.direct_dependents(&parser).is_empty());
        assert_eq!(parent.extension_membership(&member), Some("parsers"));
        Ok(())
    }

    #[test]
    fn cascade_masks_inherited_parser_and_recreation_replaces_its_edges() -> testresult::TestResult
    {
        let parent = schema_creation::apply(
            callbacks()?,
            &format!(
                "CREATE SCHEMA other;
             CREATE TEXT SEARCH PARSER other.existing ({OPTIONS});
             CREATE FUNCTION public.replacement(internal, int4)
               RETURNS internal AS 'prsd_start' LANGUAGE internal;
             CREATE EXTENSION parsers;
             ALTER EXTENSION parsers ADD TEXT SEARCH PARSER existing;"
            ),
        )?
        .freeze();
        let name = FullName::with_schema("public", "existing");
        let other = FullName::with_schema("other", "existing");
        let parser = DependencyIdentity::TextSearchParser(name.clone());
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_PARSER, &name);
        let owner = DependencyIdentity::Extension("parsers".into());
        let start = parent
            .text_search_parser(&name)
            .unwrap()
            .callbacks()
            .next()
            .unwrap();
        let mut child = schema_creation::child(parent.clone());
        assert!(
            start.arguments().unwrap()[1]
                .as_ref()
                .unwrap()
                .same_catalog_type(&PgBuiltInType::int4(), &child)
        );
        let start = DependencyIdentity::Routine(start.clone().into());
        child = schema_creation::apply(
            child,
            "CREATE EXTENSION other_parsers;
             ALTER EXTENSION other_parsers DROP TEXT SEARCH PARSER public.existing;
             ALTER EXTENSION parsers ADD TEXT SEARCH PARSER existing;
             ALTER EXTENSION parsers ADD TEXT SEARCH PARSER public.missing;",
        )?;
        assert_eq!(child.problems().len(), 3, "{:?}", child.problems());
        assert_eq!(child.extension_membership(&member), Some("parsers"));
        assert_eq!(
            child.direct_dependencies(&parser),
            parent.direct_dependencies(&parser)
        );
        assert_eq!(
            child.direct_dependents(&parser),
            parent.direct_dependents(&parser)
        );

        let child = schema_creation::apply(child, "DROP EXTENSION parsers CASCADE;")?;
        assert!(child.text_search_parser(&name).is_none());
        assert!(child.text_search_parser(&other).is_some());
        assert_eq!(
            visible_parsers(&child, &parent),
            std::slice::from_ref(&other)
        );
        assert_eq!(child.extension_membership(&member), None);
        for removed in [&parser, &owner] {
            assert!(child.direct_dependencies(removed).is_empty());
            assert!(child.direct_dependents(removed).is_empty());
        }
        assert!(
            child
                .direct_dependents(&start)
                .iter()
                .all(|edge| edge.dependent() != &parser)
        );
        assert!(
            child
                .get_function_impl(&FullName::with_schema("public", "parser_start"))
                .is_some()
        );

        let child = schema_creation::apply(
            child,
            &format!(
                "CREATE TEXT SEARCH PARSER public.existing ({});",
                OPTIONS.replace(
                    "START = parser_start",
                    "START = parser_start, START = replacement"
                )
            ),
        )?;
        let replacement = child.text_search_parser(&name).unwrap();
        let routine =
            DependencyIdentity::Routine(replacement.callbacks().next().unwrap().clone().into());
        assert_ne!(routine, start);
        assert!(child.dependency_targets(&parser).contains(&routine));
        assert!(!child.dependency_targets(&parser).contains(&start));
        assert!(
            child
                .direct_dependents(&routine)
                .iter()
                .any(|edge| edge.dependent() == &parser)
        );
        assert_eq!(child.extension_membership(&member), None);
        assert_eq!(visible_parsers(&child, &parent), [other, name.clone()]);
        assert!(parent.text_search_parser(&name).is_some());
        assert_eq!(parent.extension_membership(&member), Some("parsers"));
        assert!(parent.dependency_targets(&parser).contains(&start));
        Ok(())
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
