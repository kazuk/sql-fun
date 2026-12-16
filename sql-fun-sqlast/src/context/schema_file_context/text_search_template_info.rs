use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, TextSearchTemplateInfoRead, TextSearchTemplateInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity, TextSearchTemplateDefinition,
    },
};

impl TextSearchTemplateInfoRead for SchemaCatalog {
    fn text_search_template(&self, name: &FullName) -> Option<&TextSearchTemplateDefinition> {
        match self.text_search_templates.get(name) {
            Some(local) => local.as_ref(),
            None => self.base.text_search_template(name),
        }
    }
}

impl TextSearchTemplateInfoWrite for SchemaFileContext {
    fn register_text_search_template(mut self, definition: &TextSearchTemplateDefinition) -> Self {
        let name = definition.name();
        self.inner
            .catalog
            .text_search_templates
            .insert(name.clone(), Some(definition.clone()));
        // Keep exact routine bindings in the analysis graph. PostgreSQL omits
        // dependency rows for pinned objects, but routine identities here carry
        // no pinning metadata. Removing a template never follows its prerequisites.
        let action = DependentTextSearchTemplate::registration(name, DependencyKind::Normal);
        for callback in definition.callbacks() {
            self.register_dependency(
                DependencyIdentity::Routine(Arc::new(callback.clone())),
                action.clone(),
            );
        }
        self.inner.catalog.register_namespace(name, action);
        self.record_named_extension_member(ObjectKind::TEXT_SEARCH_TEMPLATE, name);
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchTemplate(FullName);

impl DependentTextSearchTemplate {
    pub(super) fn registration(name: &FullName, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::TextSearchTemplate(name.clone()),
            kind,
            Arc::new(Self(name.clone())),
        )
    }
}

impl CatalogDependent for DependentTextSearchTemplate {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_TEMPLATE, &self.0);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_templates
            .insert(self.0.clone(), None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, FrozenBaseContext, NamedCatalogKind,
            OwnershipInfoRead, ParseContext, TextSearchDictionaryInfoRead,
            TextSearchTemplateInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{
            AnalysisError, CreateFunction, FunctionOverloadCollection, FunctionParam,
            OverloadVariant, OwnershipIdentity, TypeReference,
        },
        test_helpers::{TestParseContext, schema_creation, search_path::search_path},
    };

    fn fixture() -> Result<FrozenBaseContext, AnalysisError> {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public", "other"]));
        inventory.setup_type(TypeReference::from_master_type_name("internal"));
        let parent = schema_creation::apply(
            schema_creation::child(inventory.freeze()),
            "CREATE SCHEMA other;
             CREATE EXTENSION template_owner;
             CREATE EXTENSION dictionary_owner;
             CREATE FUNCTION public.init_cb(internal)
                 RETURNS internal AS 'fixture' LANGUAGE C;
             CREATE FUNCTION public.lexize_cb(internal, internal, internal, internal)
                 RETURNS internal AS 'fixture' LANGUAGE C;
             CREATE FUNCTION public.replacement(internal, internal, internal, internal)
                 RETURNS internal AS 'fixture' LANGUAGE C;
             CREATE TEXT SEARCH TEMPLATE public.shared
                 (INIT = init_cb, LEXIZE = lexize_cb);
             CREATE TEXT SEARCH TEMPLATE other.shared (LEXIZE = public.replacement);
             CREATE TEXT SEARCH DICTIONARY public.dep (TEMPLATE = public.shared);
             CREATE TEXT SEARCH DICTIONARY other.dep (TEMPLATE = other.shared);
             ALTER EXTENSION template_owner ADD TEXT SEARCH TEMPLATE shared;
             ALTER EXTENSION dictionary_owner ADD TEXT SEARCH DICTIONARY public.dep;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        Ok(parent.freeze())
    }

    #[test]
    fn template_lifecycle_across_extension_owners() -> testresult::TestResult {
        let parent = fixture()?;
        let name = FullName::with_schema("public", "shared");
        let other = FullName::with_schema("other", "shared");
        let dict_name = FullName::with_schema("public", "dep");
        let other_dictionary = FullName::with_schema("other", "dep");
        let template = DependencyIdentity::TextSearchTemplate(name.clone());
        let dictionary = DependencyIdentity::TextSearchDictionary(dict_name.clone());
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_TEMPLATE, &name);
        let dict_member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, &dict_name);
        let owner = DependencyIdentity::Extension("template_owner".into());
        let dict_owner = DependencyIdentity::Extension("dictionary_owner".into());
        let callbacks: Vec<_> = parent
            .text_search_template(&name)
            .unwrap()
            .callbacks()
            .map(|routine| DependencyIdentity::Routine(routine.clone().into()))
            .collect();
        assert_eq!(callbacks.len(), 2);
        for callback in &callbacks {
            assert_normal_edge(&parent, &template, callback);
        }
        assert_normal_edge(&parent, &dictionary, &template);

        let detached = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "ALTER EXTENSION template_owner DROP TEXT SEARCH TEMPLATE public.shared;
             DROP EXTENSION template_owner;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert_eq!(detached.extension_membership(&member), None);
        assert_eq!(
            detached.extension_membership(&dict_member),
            Some("dictionary_owner")
        );
        assert!(detached.text_search_template(&name).is_some());
        assert!(detached.text_search_dictionary(&dict_name).is_some());
        for callback in &callbacks {
            assert_normal_edge(&detached, &template, callback);
        }
        assert_normal_edge(&detached, &dictionary, &template);

        let removed = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "DROP EXTENSION template_owner CASCADE;",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("template_owner"));
        assert!(!removed.extension_exists("dictionary_owner"));
        assert!(removed.text_search_template(&name).is_none());
        assert!(removed.text_search_template(&other).is_some());
        assert!(removed.text_search_dictionary(&dict_name).is_none());
        assert_eq!(removed.extension_membership(&member), None);
        assert_eq!(removed.extension_membership(&dict_member), None);
        for identity in [&template, &dictionary, &owner, &dict_owner] {
            assert!(removed.direct_dependencies(identity).is_empty());
            assert!(removed.direct_dependents(identity).is_empty());
        }
        assert_visible(&removed, &parent, &[&other], &[&other_dictionary]);

        let recreated = schema_creation::apply(
            removed,
            "CREATE TEXT SEARCH TEMPLATE public.shared (LEXIZE = public.replacement);",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        let replacement = recreated.text_search_template(&name).unwrap();
        let replacement =
            DependencyIdentity::Routine(replacement.callbacks().next().unwrap().clone().into());
        assert_normal_edge(&recreated, &template, &replacement);
        assert_eq!(
            recreated.dependency_targets(&template),
            &[replacement, DependencyIdentity::Schema("public".into())]
        );
        for callback in &callbacks {
            assert!(recreated.direct_dependents(callback).is_empty());
            let DependencyIdentity::Routine(routine) = callback else {
                unreachable!()
            };
            assert!(recreated.exact_routine_definition(routine).is_some());
            assert_normal_edge(&parent, &template, callback);
        }
        assert!(recreated.text_search_dictionary(&dict_name).is_none());
        assert_eq!(recreated.extension_membership(&member), None);
        assert_visible(&recreated, &parent, &[&other, &name], &[&other_dictionary]);
        assert_eq!(
            recreated
                .text_search_dictionary(&other_dictionary)
                .unwrap()
                .template(),
            &other,
        );
        assert_eq!(parent.extension_membership(&member), Some("template_owner"));
        assert_eq!(
            parent.extension_membership(&dict_member),
            Some("dictionary_owner")
        );
        assert_normal_edge(&parent, &dictionary, &template);
        Ok(())
    }

    #[rstest::rstest]
    #[case::restrict("DROP EXTENSION template_owner RESTRICT;")]
    #[case::duplicate_add("ALTER EXTENSION template_owner ADD TEXT SEARCH TEMPLATE shared;")]
    #[case::wrong_owner(
        "ALTER EXTENSION dictionary_owner DROP TEXT SEARCH TEMPLATE public.shared;"
    )]
    fn rejected_transition_preserves_catalog(#[case] sql: &str) -> testresult::TestResult {
        let parent = fixture()?;
        let template_names = [
            FullName::with_schema("public", "shared"),
            FullName::with_schema("other", "shared"),
        ];
        let dictionary_names = [
            FullName::with_schema("public", "dep"),
            FullName::with_schema("other", "dep"),
        ];
        let mut identities = vec![
            DependencyIdentity::Extension("template_owner".into()),
            DependencyIdentity::Extension("dictionary_owner".into()),
        ];
        for name in &template_names {
            identities.push(DependencyIdentity::TextSearchTemplate(name.clone()));
            identities.extend(
                parent
                    .text_search_template(name)
                    .unwrap()
                    .callbacks()
                    .map(|routine| DependencyIdentity::Routine(routine.clone().into())),
            );
        }
        for name in &dictionary_names {
            identities.push(DependencyIdentity::TextSearchDictionary(name.clone()));
        }

        let inspect = |catalog: &dyn BaseParseContext| {
            let definitions = template_names
                .iter()
                .map(|name| {
                    let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_TEMPLATE, name);
                    let callbacks = catalog
                        .text_search_template(name)
                        .unwrap()
                        .callbacks()
                        .cloned()
                        .collect::<Vec<_>>();
                    (
                        callbacks,
                        catalog.extension_membership(&member).map(str::to_owned),
                    )
                })
                .collect::<Vec<_>>();
            let dictionaries = dictionary_names
                .iter()
                .map(|name| {
                    let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, name);
                    (
                        catalog
                            .text_search_dictionary(name)
                            .unwrap()
                            .template()
                            .clone(),
                        catalog.extension_membership(&member).map(str::to_owned),
                    )
                })
                .collect::<Vec<_>>();
            let edges = identities
                .iter()
                .map(|identity| {
                    (
                        catalog.dependency_targets(identity).to_vec(),
                        catalog.direct_dependencies(identity),
                        catalog.direct_dependents(identity),
                    )
                })
                .collect::<Vec<_>>();
            let extensions =
                ["template_owner", "dictionary_owner"].map(|name| catalog.extension_exists(name));
            (definitions, dictionaries, edges, extensions)
        };
        let before = inspect(&parent);
        let rejected = schema_creation::apply(schema_creation::child(parent.clone()), sql)?;
        assert_eq!(rejected.problems().len(), 1);
        assert_eq!(inspect(&rejected), before);
        assert_eq!(inspect(&parent), before);
        Ok(())
    }

    #[rstest::rstest]
    #[case::bootstrap("dsimple_init", "dsimple_lexize")]
    #[case::snowball("dsnowball_init", "dsnowball_lexize")]
    fn keeps_exact_builtin_callback_bindings(
        #[case] init: &str,
        #[case] lexize: &str,
    ) -> testresult::TestResult {
        let mut inventory = TestParseContext::default();
        let internal = TypeReference::from_master_type_name("internal");
        inventory.setup_type(internal.clone());
        let mut catalog = schema_creation::child(inventory.freeze());
        for (name, arity) in [(init, 1), (lexize, 4)] {
            let param = FunctionParam::new_input_param(&None, &Some(internal.clone()), &None);
            let overload =
                OverloadVariant::new(&Some(internal.clone()), &vec![param; arity], false, false);
            let name = FullName::with_schema("pg_catalog", name);
            let mut routine =
                CreateFunction::new(&name, &FunctionOverloadCollection::new(&[overload]), &None);
            routine.set_builtin_properties(false, false);
            catalog.inner.catalog.functions.insert(&name, &routine);
        }
        let catalog = schema_creation::apply(
            catalog,
            &format!(
                "CREATE TEXT SEARCH TEMPLATE public.probe (INIT = pg_catalog.{init}, LEXIZE = pg_catalog.{lexize});"
            ),
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let name = FullName::with_schema("public", "probe");
        let template = DependencyIdentity::TextSearchTemplate(name.clone());
        let definition = catalog.text_search_template(&name).unwrap();
        assert_eq!(catalog.direct_dependencies(&template).len(), 3);
        for (callback, (expected, arity)) in definition.callbacks().zip([(init, 1), (lexize, 4)]) {
            assert_eq!(
                callback.name(),
                &FullName::with_schema("pg_catalog", expected)
            );
            assert_eq!(callback.arguments().unwrap().len(), arity);
            assert_normal_edge(
                &catalog,
                &template,
                &DependencyIdentity::Routine(callback.clone().into()),
            );
        }
        Ok(())
    }

    #[test]
    fn script_template_is_removed_through_owned_sequence() -> testresult::TestResult {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public"]));
        for name in ["internal", "int4", "int8"] {
            inventory.setup_type(TypeReference::from_master_type_name(name));
        }
        let mut catalog = schema_creation::apply(
            schema_creation::child(inventory.freeze()),
            "CREATE TABLE public.extension_root (id integer);
             CREATE SEQUENCE public.extension_root_id_seq OWNED BY public.extension_root.id;
             CREATE FUNCTION public.lexize_cb(internal, internal, internal, internal)
                 RETURNS internal AS 'fixture' LANGUAGE C;",
        )?;
        catalog.enter_extension_script("template_owner", Some("public"));
        let parent = schema_creation::apply(
            catalog,
            "CREATE TEXT SEARCH TEMPLATE public.member (LEXIZE = public.lexize_cb);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let name = FullName::with_schema("public", "member");
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_TEMPLATE, &name);
        assert_eq!(parent.extension_membership(&member), Some("template_owner"));
        let removed = schema_creation::apply(
            schema_creation::child(parent.freeze()),
            "ALTER EXTENSION template_owner ADD SEQUENCE public.extension_root_id_seq;
             DROP TABLE public.extension_root CASCADE;",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("template_owner"));
        assert!(removed.text_search_template(&name).is_none());
        assert_eq!(removed.extension_membership(&member), None);
        Ok(())
    }

    fn assert_normal_edge(
        catalog: &impl BaseParseContext,
        source: &DependencyIdentity,
        target: &DependencyIdentity,
    ) {
        assert!(
            catalog
                .direct_dependencies(source)
                .iter()
                .any(|edge| { edge.target() == target && edge.kind() == DependencyKind::Normal })
        );
        assert!(
            catalog.direct_dependents(target).iter().any(|edge| {
                edge.dependent() == source && edge.kind() == DependencyKind::Normal
            })
        );
    }

    fn assert_visible(
        catalog: &impl BaseParseContext,
        parent: &impl BaseParseContext,
        templates: &[&FullName],
        dictionaries: &[&FullName],
    ) {
        let mut visible_templates = Vec::new();
        let mut visible_dictionaries = Vec::new();
        for layer in [catalog as &dyn BaseParseContext, parent] {
            layer.local_named_objects(&mut |kind, name| {
                if matches!(kind, NamedCatalogKind::TextSearchTemplate)
                    && catalog
                        .text_search_template(name)
                        .zip(layer.text_search_template(name))
                        .is_some_and(|(effective, local)| std::ptr::eq(effective, local))
                {
                    visible_templates.push(name.clone());
                }
                if matches!(kind, NamedCatalogKind::TextSearchDictionary)
                    && catalog
                        .text_search_dictionary(name)
                        .zip(layer.text_search_dictionary(name))
                        .is_some_and(|(effective, local)| std::ptr::eq(effective, local))
                {
                    visible_dictionaries.push(name.clone());
                }
            });
        }
        visible_templates.sort_by_key(ToString::to_string);
        visible_dictionaries.sort_by_key(ToString::to_string);
        assert_eq!(visible_templates.iter().collect::<Vec<_>>(), templates);
        assert_eq!(
            visible_dictionaries.iter().collect::<Vec<_>>(),
            dictionaries
        );
    }
}
