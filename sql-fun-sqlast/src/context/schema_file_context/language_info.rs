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
    sem::{AnalysisError, ExtensionMembershipChange, LanguageDefinition, OwnershipIdentity},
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
        context
            .inner
            .catalog
            .languages
            .remove(&self.0, source.source_span());
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn store_language_definition(
        &mut self,
        language: &LanguageDefinition,
        is_new: bool,
    ) {
        let name = language.name();
        self.inner.catalog.languages.insert(language);
        if is_new {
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
        ast::{ObjectKind, StatementNode},
        context::{
            BaseParseContext, ExtensionInfoRead, MutSourcePathWithSpan, OwnershipInfoRead,
            ParseContext,
            dependency::{DependencyEdge, DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{
            CreateFunction, CreateLanguage, OwnedObjectDefinition, OwnerSpecification,
            OwnershipIdentity, PgBuiltInType,
        },
        test_helpers::{
            apply_ownership_sql, graph, language_catalog as catalog, ownership_statement, routine,
            schema_layer, source_span,
        },
    };

    #[test]
    fn replaces_handler_bindings_and_preserves_rejected_replacements() -> testresult::TestResult {
        let parent = catalog()?.freeze();
        let mut child = schema_layer(std::path::Path::new("replacement.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        let name = FullName::from_local_name("sample");
        let other = FullName::from_local_name("another");
        let member = OwnershipIdentity::named(ObjectKind::LANGUAGE, &name);
        let run = routine(ObjectKind::FUNCTION, "run", &[]);
        let invoke = routine(ObjectKind::PROCEDURE, "invoke", &[]);
        let definition = parent.language_definition(&name).unwrap();
        let original_handlers: Vec<_> = definition
            .routine_dependencies()
            .cloned()
            .map(|id| DependencyIdentity::Routine(id.into()))
            .collect();
        let language = DependencyIdentity::Language(name.clone());
        let outgoing = graph(&parent, &original_handlers);
        let parent_ownership = parent.ownership_definitions(ObjectKind::LANGUAGE, &name);

        let mut child = apply_ownership_sql(child, "CREATE OR REPLACE LANGUAGE sample HANDLER public.second INLINE public.inline_b VALIDATOR public.validator_b")?.into_context();
        let changed = child.language_definition(&name).unwrap();
        assert!(!changed.is_trusted());
        assert_eq!(
            changed.handler().routine_name(),
            &FullName::with_schema("public", "second")
        );
        assert_eq!(
            changed.inline().unwrap().routine_name(),
            &FullName::with_schema("public", "inline_b")
        );
        assert_eq!(
            changed.validator().unwrap().routine_name(),
            &FullName::with_schema("public", "validator_b")
        );
        let new_handler_nodes: Vec<_> = changed
            .routine_dependencies()
            .cloned()
            .map(|id| DependencyIdentity::Routine(id.into()))
            .collect();
        for target in &new_handler_nodes {
            assert!(child.dependency_targets(&language).contains(target));
            assert!(
                child
                    .registered_dependents(target)
                    .iter()
                    .any(|edge| edge.dependent() == &language)
            );
        }
        for target in &original_handlers {
            assert!(!child.dependency_targets(&language).contains(target));
            assert!(
                !child
                    .registered_dependents(target)
                    .iter()
                    .any(|edge| edge.dependent() == &language)
            );
        }
        assert_eq!(
            child.language_definition(&other),
            parent.language_definition(&other)
        );

        for sql in [
            "CREATE OR REPLACE TRUSTED LANGUAGE sample HANDLER public.second",
            "CREATE OR REPLACE FUNCTION public.run() RETURNS integer LANGUAGE another AS 'body'",
            "CREATE OR REPLACE PROCEDURE public.invoke() LANGUAGE another AS 'body'",
        ] {
            child = apply_ownership_sql(child, sql)?.into_context();
        }
        let cleared = child.language_definition(&name).unwrap().clone();
        assert!(cleared.is_trusted());
        assert!(cleared.inline().is_none());
        assert!(cleared.validator().is_none());
        assert!(
            !child
                .dependency_targets(&language)
                .contains(&new_handler_nodes[1])
        );
        assert!(
            !child
                .dependency_targets(&language)
                .contains(&new_handler_nodes[2])
        );
        for target in &new_handler_nodes[1..] {
            assert!(
                !child
                    .registered_dependents(target)
                    .iter()
                    .any(|edge| edge.dependent() == &language)
            );
        }
        let another = DependencyIdentity::Language(other);
        let run_node = DependencyIdentity::Routine(run.clone().into());
        let invoke_node = DependencyIdentity::Routine(invoke.clone().into());
        for routine in [&run_node, &invoke_node] {
            assert!(child.dependency_targets(routine).contains(&another));
            assert!(!child.dependency_targets(routine).contains(&language));
            assert!(
                child
                    .registered_dependents(&another)
                    .iter()
                    .any(|edge| edge.dependent() == routine)
            );
            assert!(
                !child
                    .registered_dependents(&language)
                    .iter()
                    .any(|edge| edge.dependent() == routine)
            );
        }
        let nodes: Vec<_> = [language, another, run_node, invoke_node]
            .into_iter()
            .chain(original_handlers.iter().cloned())
            .chain(new_handler_nodes)
            .collect();
        let id = child.inner.catalog.languages.id(&name).unwrap();
        let before = graph(&child, &nodes);
        let before_routine = child.exact_routine_definition(&run).unwrap();
        let before_owner = before_routine.owner().cloned();
        assert_eq!(
            before_routine.owner(),
            parent.exact_routine_definition(&run).unwrap().owner()
        );
        let before_lookup = before_routine.language().cloned();
        let before_return = before_routine
            .overloads()
            .get_at(0)
            .unwrap()
            .ret_type()
            .clone();

        let StatementNode::CreateLanguage(ast) = ownership_statement(
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.first INLINE public.missing",
        )?
        else {
            panic!("expected a language declaration");
        };
        child.begin_parameter_type_analysis();
        let rejected = CreateLanguage::analyze(&ast, &mut child)?;
        assert!(!rejected.is_applicable());
        assert_eq!(child.analysis_state_mut().take_problems().len(), 1);
        child.finish_analysis(Ok(()))?;
        rejected.publish(&mut child);
        assert_eq!(child.language_definition(&name), Some(&cleared));
        assert_eq!(child.inner.catalog.languages.id(&name), Some(id));
        assert_eq!(graph(&child, &nodes), before);

        let StatementNode::Function(ast) = ownership_statement(
            "CREATE OR REPLACE FUNCTION public.run() RETURNS integer LANGUAGE missing AS 'body'",
        )?
        else {
            panic!("expected a routine declaration");
        };
        child.begin_parameter_type_analysis();
        let rejected = CreateFunction::analyze_declaration(&ast, &mut child)?;
        assert!(!rejected.is_applicable());
        assert!(
            rejected
                .language()
                .is_some_and(|lookup| lookup.identity().is_none())
        );
        assert_eq!(child.analysis_state_mut().take_problems().len(), 1);
        child.finish_analysis(Ok(()))?;
        let mut child = child.apply_create_function(&rejected, false)?;
        assert!(child.problems().is_empty());
        for sql in [
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.first INLINE public.missing",
            "CREATE OR REPLACE FUNCTION public.run() RETURNS integer LANGUAGE missing AS 'body'",
        ] {
            let count = child.problems().len();
            child = apply_ownership_sql(child, sql)?.into_context();
            assert_eq!(child.problems().len(), count + 1);
            assert_eq!(child.language_definition(&name), Some(&cleared));
            assert_eq!(child.inner.catalog.languages.id(&name), Some(id));
            assert_eq!(graph(&child, &nodes), before);
        }
        let surviving = child.exact_routine_definition(&run).unwrap();
        assert_eq!(surviving.owner(), before_owner.as_ref());
        assert_eq!(surviving.language(), before_lookup.as_ref());
        assert_eq!(
            surviving.overloads().get_at(0).unwrap().ret_type(),
            &before_return
        );
        assert_eq!(child.language_definition(&name), Some(&cleared));
        assert_eq!(child.inner.catalog.languages.id(&name), Some(id));
        assert_eq!(graph(&child, &nodes), before);
        assert_eq!(graph(&parent, &original_handlers), outgoing);
        assert_eq!(parent.language_definition(&name), Some(definition));
        assert_eq!(
            child.ownership_definitions(ObjectKind::LANGUAGE, &name)[0].owner(),
            parent_ownership[0].owner()
        );
        assert_eq!(child.extension_membership(&member), Some("lang_owner"));
        assert_eq!(child.extension_membership(&run), Some("routine_owner"));
        assert_eq!(child.extension_membership(&invoke), Some("routine_owner"));
        Ok(())
    }

    #[test]
    fn extension_drop_is_atomic_and_removal_cleans_both_indexes() -> testresult::TestResult {
        let parent = catalog()?.freeze();
        let mut child = schema_layer(std::path::Path::new("drop.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        let name = FullName::from_local_name("sample");
        let member = OwnershipIdentity::named(ObjectKind::LANGUAGE, &name);
        let language = DependencyIdentity::Language(name.clone());
        let run = routine(ObjectKind::FUNCTION, "run", &[]);
        let invoke = routine(ObjectKind::PROCEDURE, "invoke", &[]);
        let run_node = DependencyIdentity::Routine(run.clone().into());
        let invoke_node = DependencyIdentity::Routine(invoke.clone().into());
        let lang_owner = DependencyIdentity::Extension("lang_owner".into());
        let routine_owner = DependencyIdentity::Extension("routine_owner".into());
        let handler = routine(ObjectKind::FUNCTION, "first", &[]);
        let handler_node = DependencyIdentity::Routine(handler.clone().into());
        let nodes = [
            language.clone(),
            run_node.clone(),
            invoke_node.clone(),
            lang_owner,
            routine_owner,
            handler_node.clone(),
        ];
        let before = graph(&child, &nodes);
        let rejected =
            apply_ownership_sql(child, "DROP EXTENSION lang_owner RESTRICT")?.into_context();
        assert_eq!(rejected.problems().len(), 1);
        assert!(rejected.extension_exists("lang_owner"));
        assert!(rejected.extension_exists("routine_owner"));
        assert_eq!(
            rejected.language_definition(&name),
            parent.language_definition(&name)
        );
        assert_eq!(rejected.extension_membership(&member), Some("lang_owner"));
        assert_eq!(rejected.extension_membership(&run), Some("routine_owner"));
        assert!(rejected.exact_routine_definition(&run).is_some());
        assert!(rejected.exact_routine_definition(&invoke).is_some());
        assert_eq!(graph(&rejected, &nodes), before);

        let detached =
            apply_ownership_sql(rejected, "ALTER EXTENSION lang_owner DROP LANGUAGE sample")?
                .into_context();
        assert_eq!(detached.extension_membership(&member), None);
        assert_eq!(
            detached.language_definition(&name),
            parent.language_definition(&name)
        );
        let mut expected = before.clone();
        for (dependencies, dependents) in &mut expected {
            let keep = |edge: &DependencyEdge| {
                !(edge.kind() == DependencyKind::ExtensionMember && edge.dependent() == &language
                    || edge.kind() == DependencyKind::ExtensionOwner && edge.target() == &language)
            };
            dependencies.retain(keep);
            dependents.retain(keep);
        }
        assert_eq!(graph(&detached, &nodes), expected);
        let attached =
            apply_ownership_sql(detached, "ALTER EXTENSION lang_owner ADD LANGUAGE sample")?
                .into_context();
        let id = attached.inner.catalog.languages.id(&name).unwrap();
        let dropped =
            apply_ownership_sql(attached, "DROP EXTENSION lang_owner CASCADE")?.into_context();
        assert!(!dropped.extension_exists("lang_owner"));
        assert!(!dropped.extension_exists("routine_owner"));
        assert!(dropped.language_definition(&name).is_none());
        dropped
            .inner
            .catalog
            .languages
            .list(&mut |_, _| panic!("unexpected local language"));
        assert!(
            dropped
                .ownership_definitions(ObjectKind::LANGUAGE, &name)
                .is_empty()
        );
        assert_eq!(dropped.extension_membership(&member), None);
        assert_eq!(dropped.extension_membership(&run), None);
        assert_eq!(dropped.extension_membership(&invoke), None);
        assert!(dropped.exact_routine_definition(&run).is_none());
        assert!(dropped.exact_routine_definition(&invoke).is_none());
        assert!(dropped.exact_routine_definition(&handler).is_some());
        let overload = routine(ObjectKind::FUNCTION, "run", &[Some(PgBuiltInType::int4())]);
        assert!(dropped.exact_routine_definition(&overload).is_some());
        for node in &nodes[..5] {
            assert!(dropped.direct_dependencies(node).is_empty());
            assert!(dropped.direct_dependents(node).is_empty());
        }
        assert_eq!(dropped.registered_dependents(&handler_node).len(), 1);
        assert_eq!(graph(&parent, &nodes), before);

        let frozen = dropped.freeze();
        let dropped = schema_layer(std::path::Path::new("recreate.sql"), &frozen);
        assert!(dropped.language_definition(&name).is_none());
        dropped
            .inner
            .catalog
            .languages
            .list(&mut |_, _| panic!("unexpected local language"));
        assert!(dropped.inner.catalog.languages.was_removed(&name, id));
        let recreated =
            apply_ownership_sql(dropped, "CREATE LANGUAGE sample HANDLER public.second")?
                .into_context();
        assert_eq!(
            recreated
                .language_definition(&name)
                .unwrap()
                .handler()
                .routine_name(),
            &FullName::with_schema("public", "second")
        );
        assert_ne!(recreated.inner.catalog.languages.id(&name).unwrap(), id);
        let mut count = 0;
        recreated.inner.catalog.languages.list(&mut |_, local| {
            assert_eq!(local, &name);
            count += 1;
        });
        assert_eq!(count, 1);
        assert_eq!(recreated.extension_membership(&member), None);
        let second =
            DependencyIdentity::Routine(routine(ObjectKind::FUNCTION, "second", &[]).into());
        assert_eq!(
            recreated.dependency_targets(&language),
            std::slice::from_ref(&second)
        );
        assert!(recreated.registered_dependents(&second).iter().any(|edge| {
            edge.dependent() == &language && edge.kind() == DependencyKind::Normal
        }));
        assert!(
            !recreated
                .registered_dependents(&handler_node)
                .iter()
                .any(|edge| { edge.dependent() == &language })
        );
        assert!(recreated.registered_dependents(&language).is_empty());
        Ok(())
    }

    #[rstest::rstest]
    #[case::internal("internal")]
    #[case::c("c")]
    #[case::sql("sql")]
    fn pinned_language_replacement_preserves_catalog_identity(
        #[case] language: &str,
    ) -> testresult::TestResult {
        let mut context = catalog()?;
        let name = FullName::from_local_name(language);
        let member = OwnershipIdentity::named(ObjectKind::LANGUAGE, &name);
        let owner = OwnerSpecification::session_user();
        context.insert_owned_object(&OwnedObjectDefinition::new(&member, Some(&owner)));
        let context = apply_ownership_sql(
            context,
            &format!("ALTER EXTENSION lang_owner ADD LANGUAGE {language}"),
        )?
        .into_context();
        let parent = context.freeze();
        let mut child = schema_layer(std::path::Path::new("replace-pinned.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        let language_node = DependencyIdentity::Language(name.clone());
        let extension_node = DependencyIdentity::Extension("lang_owner".into());
        let parent_graph = graph(&parent, &[language_node.clone(), extension_node.clone()]);
        let mut child = apply_ownership_sql(
            child,
            &format!(
                "CREATE OR REPLACE TRUSTED LANGUAGE {language} HANDLER public.first \
                 INLINE public.inline_a VALIDATOR public.validator_a"
            ),
        )?
        .into_context();
        assert!(child.problems().is_empty());

        let id = child.inner.catalog.languages.id(&name).unwrap();
        let definition = child.language_definition(&name).unwrap().clone();
        assert!(definition.is_trusted());
        assert_eq!(
            definition.handler().routine_name(),
            &FullName::with_schema("public", "first")
        );
        assert_eq!(
            definition.inline().unwrap().routine_name(),
            &FullName::with_schema("public", "inline_a")
        );
        assert_eq!(
            definition.validator().unwrap().routine_name(),
            &FullName::with_schema("public", "validator_a")
        );
        let handlers = definition
            .routine_dependencies()
            .cloned()
            .map(|identity| DependencyIdentity::Routine(identity.into()));
        let nodes: Vec<_> = [language_node.clone(), extension_node.clone()]
            .into_iter()
            .chain(handlers)
            .collect();
        for routine in &nodes[2..] {
            assert!(child.dependency_targets(&language_node).contains(routine));
            assert!(child.registered_dependents(routine).iter().any(|edge| {
                edge.dependent() == &language_node && edge.kind() == DependencyKind::Normal
            }));
        }
        let expected = graph(&child, &nodes);
        assert_eq!(expected[1], parent_graph[1]);
        assert_eq!(
            child.ownership_definitions(ObjectKind::LANGUAGE, &name)[0].owner(),
            Some(&owner)
        );
        assert_eq!(child.extension_membership(&member), Some("lang_owner"));
        for declaration in [
            format!("CREATE OR REPLACE LANGUAGE {language} HANDLER public.run"),
            format!("CREATE LANGUAGE {language} HANDLER public.second"),
        ] {
            let count = child.problems().len();
            child = apply_ownership_sql(child, &declaration)?.into_context();
            assert_eq!(child.problems().len(), count + 1);
            assert_eq!(child.language_definition(&name), Some(&definition));
            assert_eq!(child.inner.catalog.languages.id(&name), Some(id));
            let owners = child.ownership_definitions(ObjectKind::LANGUAGE, &name);
            assert_eq!(owners.len(), 1);
            assert_eq!(owners[0].identity(), &member);
            assert_eq!(owners[0].owner(), Some(&owner));
            assert_eq!(child.extension_membership(&member), Some("lang_owner"));
            assert_eq!(graph(&child, &nodes), expected);
        }

        let replacement = format!("CREATE OR REPLACE LANGUAGE {language} HANDLER public.second");
        let child = apply_ownership_sql(child, &replacement)?.into_context();
        assert_eq!(child.inner.catalog.languages.id(&name), Some(id));
        assert_eq!(
            child
                .language_definition(&name)
                .unwrap()
                .handler()
                .routine_name(),
            &FullName::with_schema("public", "second")
        );
        let frozen = child.freeze();
        let descendant = schema_layer(std::path::Path::new("inherited.sql"), &frozen);
        let replacement = format!("CREATE OR REPLACE LANGUAGE {language} HANDLER public.first");
        let descendant = apply_ownership_sql(descendant, &replacement)?.into_context();
        assert!(descendant.problems().is_empty());
        assert_eq!(descendant.inner.catalog.languages.id(&name), Some(id));
        assert_eq!(
            descendant.language_definition(&name).unwrap().handler(),
            definition.handler()
        );
        assert_eq!(descendant.extension_membership(&member), Some("lang_owner"));
        assert_eq!(
            frozen
                .language_definition(&name)
                .unwrap()
                .handler()
                .routine_name(),
            &FullName::with_schema("public", "second")
        );
        assert!(parent.language_definition(&name).is_none());
        assert_eq!(
            graph(&parent, &[language_node, extension_node]),
            parent_graph
        );
        Ok(())
    }

    #[test]
    fn pinned_member_leaves_removable_peer_untouched() -> testresult::TestResult {
        let mut context = catalog()?;
        for sql in [
            "CREATE EXTENSION mixed",
            "CREATE LANGUAGE pinned_peer HANDLER public.second",
            "ALTER EXTENSION mixed ADD LANGUAGE pinned_peer",
            "ALTER EXTENSION mixed ADD LANGUAGE sql",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let name = FullName::from_local_name("pinned_peer");
        let member = OwnershipIdentity::named(ObjectKind::LANGUAGE, &name);
        let pinned = FullName::from_local_name("sql");
        let pinned_member = OwnershipIdentity::named(ObjectKind::LANGUAGE, &pinned);
        let parent = context.freeze();
        let mut child = schema_layer(std::path::Path::new("pinned.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        let nodes = [
            DependencyIdentity::Extension("mixed".into()),
            DependencyIdentity::Language(name.clone()),
            DependencyIdentity::Language(pinned),
            DependencyIdentity::Routine(routine(ObjectKind::FUNCTION, "second", &[]).into()),
        ];
        let before = graph(&parent, &nodes);
        let child = apply_ownership_sql(child, "DROP EXTENSION mixed CASCADE")?.into_context();
        assert_eq!(child.problems().len(), 1);
        assert!(child.extension_exists("mixed"));
        assert_eq!(child.extension_membership(&member), Some("mixed"));
        assert_eq!(child.extension_membership(&pinned_member), Some("mixed"));
        assert_eq!(
            child.language_definition(&name),
            parent.language_definition(&name)
        );
        assert!(child.language_definition(&name).is_some());
        assert_eq!(graph(&child, &nodes), before);
        Ok(())
    }
}
