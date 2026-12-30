//! Publish and remove template definitions in layered schema catalogs.

use std::sync::Arc;

use crate::{
    catalog_objects::TextSearchTemplate,
    context::{
        ExtensionInfoRead, TextSearchTemplateDeletion, TextSearchTemplateInfoRead,
        TextSearchTemplateInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity, TextSearchTemplateDefinition,
        TextSearchTemplateId,
    },
};

impl TextSearchTemplateInfoRead for SchemaCatalog {
    fn text_search_template(&self, name: &FullName) -> Option<&TextSearchTemplate> {
        self.text_search_templates.get(name)
    }

    fn text_search_template_by_id(&self, id: TextSearchTemplateId) -> Option<&TextSearchTemplate> {
        self.text_search_templates.by_id(id)
    }

    fn deleted_text_search_template(
        &self,
        name: &FullName,
    ) -> Option<TextSearchTemplateDeletion<'_>> {
        self.text_search_templates.deleted(name)
    }
}

impl TextSearchTemplateInfoWrite for SchemaFileContext {
    fn register_text_search_template(mut self, definition: &TextSearchTemplateDefinition) -> Self {
        let template = TextSearchTemplate::from_definition(definition, &self);
        let name = template.name();
        self.inner.catalog.text_search_templates.insert(&template);
        // Keep exact routine bindings in the analysis graph. PostgreSQL omits
        // physical rows for pinned objects, but routine identities here carry
        // no pinning metadata. Removing a template never follows its prerequisites.
        let action =
            DependentTextSearchTemplate::registration(template.id(), DependencyKind::Normal);
        for callback in template.callbacks() {
            self.register_dependency(
                DependencyIdentity::Routine(Arc::new(callback.clone())),
                action.clone(),
            );
        }
        self.inner.catalog.register_namespace(name, action);
        self.record_extension_member(&OwnershipIdentity::text_search_template(template.id()));
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchTemplate(TextSearchTemplateId);

impl DependentTextSearchTemplate {
    pub(super) fn registration(
        id: TextSearchTemplateId,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::text_search_template(id),
            kind,
            Arc::new(Self(id)),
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
        context
            .inner
            .catalog
            .text_search_templates
            .remove(self.0, source.source_span())?;
        let member = OwnershipIdentity::text_search_template(self.0);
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
        catalog_objects::Function,
        context::{
            BaseParseContext, ExtensionInfoRead, FrozenBaseContext, OwnershipInfoRead,
            ParseContext, TextSearchDictionaryInfoRead, TextSearchTemplateInfoRead,
            dependency::{
                CatalogDependent, DependencyIdentity, DependencyKind, DependencyRemovalSource,
            },
            schema_file_context::text_search_template_info::DependentTextSearchTemplate,
        },
        names::FullName,
        sem::{
            AnalysisError, CreateFunction, FunctionOverloadCollection, FunctionParam,
            OverloadVariant, OwnershipIdentity, TypeReference,
        },
        test_helpers,
        test_helpers::{TestParseContext, search_path},
    };

    fn fixture() -> Result<FrozenBaseContext, AnalysisError> {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public", "other"]));
        inventory.setup_type(TypeReference::from_master_type_name("internal"));
        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(inventory.freeze()),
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
        let template_id = parent.text_search_template(&name).unwrap().id();
        let template = DependencyIdentity::TextSearchTemplate(template_id);
        let dictionary = DependencyIdentity::TextSearchDictionary(
            parent.text_search_dictionary(&dict_name).unwrap().id(),
        );
        let member = OwnershipIdentity::text_search_template(
            parent.text_search_template(&name).unwrap().id(),
        );
        let dict_member = OwnershipIdentity::TextSearchDictionary(
            parent.text_search_dictionary(&dict_name).unwrap().id(),
        );
        let owner = test_helpers::extension_identity(&parent, "template_owner");
        let dict_owner = test_helpers::extension_identity(&parent, "dictionary_owner");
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

        let detached = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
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

        let removed = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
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
        assert_visible(&removed, &[&other], &[&other_dictionary]);

        let mut recreated = test_helpers::apply(
            removed,
            "CREATE TEXT SEARCH TEMPLATE public.shared (LEXIZE = public.replacement);",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        let replacement_id = recreated.text_search_template(&name).unwrap().id();
        assert_ne!(replacement_id, template_id);
        let stale = DependentTextSearchTemplate(template_id);
        assert!(
            stale
                .remove(
                    &mut recreated,
                    DependencyRemovalSource::from_type_drop(None)
                )
                .is_err()
        );
        let replacement = recreated.text_search_template(&name).unwrap();
        assert_eq!(replacement.id(), replacement_id);
        assert!(recreated.text_search_template_by_id(template_id).is_none());
        assert!(recreated.direct_dependencies(&template).is_empty());
        let recreated_identity = DependencyIdentity::TextSearchTemplate(replacement.id());
        assert_eq!(
            recreated
                .extension_membership(&OwnershipIdentity::text_search_template(replacement.id())),
            None
        );
        let replacement =
            DependencyIdentity::Routine(replacement.callbacks().next().unwrap().clone().into());
        assert_normal_edge(&recreated, &recreated_identity, &replacement);
        assert_eq!(
            recreated.dependency_targets(&recreated_identity),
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
        assert_visible(&recreated, &[&other, &name], &[&other_dictionary]);
        assert_eq!(
            recreated
                .text_search_template_by_id(
                    recreated
                        .text_search_dictionary(&other_dictionary)
                        .unwrap()
                        .template_id()
                )
                .unwrap()
                .name(),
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

    #[test]
    fn schema_rename_preserves_dictionary_binding_and_removal() -> testresult::TestResult {
        let parent = fixture()?;
        let old = FullName::with_schema("other", "shared");
        let new = FullName::with_schema("renamed", "shared");
        let old_dictionary = FullName::with_schema("other", "dep");
        let new_dictionary = FullName::with_schema("renamed", "dep");
        let original = parent.text_search_template(&old).unwrap();
        let id = original.id();
        let member = OwnershipIdentity::text_search_template(id);
        let identity = DependencyIdentity::TextSearchTemplate(id);
        let dictionary = DependencyIdentity::TextSearchDictionary(
            parent.text_search_dictionary(&old_dictionary).unwrap().id(),
        );
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER EXTENSION template_owner ADD TEXT SEARCH TEMPLATE other.shared;
             ALTER SCHEMA other RENAME TO renamed;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let moved = test_helpers::schema_creation_child(moved.freeze());
        assert!(moved.text_search_template(&old).is_none());
        let template = moved.text_search_template_by_id(id).unwrap();
        assert_eq!(template.name(), &new);
        assert!(template.callbacks().eq(original.callbacks()));
        assert_eq!(
            moved
                .text_search_dictionary(&new_dictionary)
                .unwrap()
                .template_id(),
            id
        );
        assert_eq!(moved.extension_membership(&member), Some("template_owner"));
        assert_normal_edge(&moved, &dictionary, &identity);
        assert_normal_edge(
            &moved,
            &identity,
            &DependencyIdentity::Schema("renamed".into()),
        );

        let drop_sql = "DROP EXTENSION template_owner CASCADE;";
        let removed = test_helpers::apply_located_ownership_sql(moved, drop_sql, drop_sql)?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        let removed = test_helpers::schema_creation_child(removed.freeze());
        assert!(removed.text_search_template_by_id(id).is_none());
        assert!(removed.text_search_dictionary(&new_dictionary).is_none());
        let deletion = removed.deleted_text_search_template(&new).unwrap();
        assert_eq!(deletion.definition().id(), id);
        assert!(deletion.source().is_some());
        assert_eq!(parent.text_search_template_by_id(id).unwrap().name(), &old);
        assert!(parent.text_search_template(&new).is_none());
        assert_eq!(parent.extension_membership(&member), None);
        assert_normal_edge(&parent, &dictionary, &identity);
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
            test_helpers::extension_identity(&parent, "template_owner"),
            test_helpers::extension_identity(&parent, "dictionary_owner"),
        ];
        for name in &template_names {
            identities.push(DependencyIdentity::TextSearchTemplate(
                parent.text_search_template(name).unwrap().id(),
            ));
            identities.extend(
                parent
                    .text_search_template(name)
                    .unwrap()
                    .callbacks()
                    .map(|routine| DependencyIdentity::Routine(routine.clone().into())),
            );
        }
        for name in &dictionary_names {
            identities.push(DependencyIdentity::TextSearchDictionary(
                parent.text_search_dictionary(name).unwrap().id(),
            ));
        }

        let inspect = |catalog: &dyn BaseParseContext| {
            let definitions = template_names
                .iter()
                .map(|name| {
                    let member = OwnershipIdentity::text_search_template(
                        catalog.text_search_template(name).unwrap().id(),
                    );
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
                    let member = OwnershipIdentity::TextSearchDictionary(
                        parent.text_search_dictionary(name).unwrap().id(),
                    );
                    (
                        catalog.text_search_dictionary(name).unwrap().template_id(),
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
        let rejected =
            test_helpers::apply(test_helpers::schema_creation_child(parent.clone()), sql)?;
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
        let mut catalog = test_helpers::schema_creation_child(inventory.freeze());
        for (name, arity) in [(init, 1), (lexize, 4)] {
            let param = FunctionParam::new_input_param(&None, &Some(internal.clone()), &None);
            let overload =
                OverloadVariant::new(&Some(internal.clone()), &vec![param; arity], false, false);
            let name = FullName::with_schema("pg_catalog", name);
            let mut routine = Function::from_definition(&CreateFunction::new(
                &name,
                &FunctionOverloadCollection::new(&[overload]),
                &None,
            ));
            routine.set_builtin_properties(false, false);
            catalog.inner.catalog.functions.insert(&name, &routine);
        }
        let catalog = test_helpers::apply(
            catalog,
            &format!(
                "CREATE TEXT SEARCH TEMPLATE public.probe (INIT = pg_catalog.{init}, LEXIZE = pg_catalog.{lexize});"
            ),
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let name = FullName::with_schema("public", "probe");
        let definition = catalog.text_search_template(&name).unwrap();
        let template = DependencyIdentity::TextSearchTemplate(definition.id());
        assert_eq!(catalog.direct_dependencies(&template).len(), 3);
        for (callback, (expected, arity)) in definition.callbacks().zip([(init, 1), (lexize, 4)]) {
            assert_eq!(
                callback.routine_name(),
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
        let mut catalog = test_helpers::apply(
            test_helpers::schema_creation_child(inventory.freeze()),
            "CREATE TABLE public.extension_root (id integer);
             CREATE SEQUENCE public.extension_root_id_seq OWNED BY public.extension_root.id;
             CREATE FUNCTION public.lexize_cb(internal, internal, internal, internal)
                 RETURNS internal AS 'fixture' LANGUAGE C;",
        )?;
        catalog.enter_extension_script("template_owner", Some("public"));
        let parent = test_helpers::apply(
            catalog,
            "CREATE TEXT SEARCH TEMPLATE public.member (LEXIZE = public.lexize_cb);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let name = FullName::with_schema("public", "member");
        let member = OwnershipIdentity::text_search_template(
            parent.text_search_template(&name).unwrap().id(),
        );
        assert_eq!(parent.extension_membership(&member), Some("template_owner"));
        let removed = test_helpers::apply(
            test_helpers::schema_creation_child(parent.freeze()),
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
        templates: &[&FullName],
        dictionaries: &[&FullName],
    ) {
        for name in templates {
            assert!(catalog.text_search_template(name).is_some());
        }
        for name in dictionaries {
            assert!(catalog.text_search_dictionary(name).is_some());
        }
    }
}
