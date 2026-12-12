use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, OwnershipInfoRead, TextSearchTemplateInfoRead,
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
        for callback in definition.callbacks() {
            if self.is_pinned_template_callback(callback) {
                continue;
            }
            self.register_dependency(
                DependencyIdentity::Routine(Arc::new(callback.clone())),
                DependentTextSearchTemplate::registration(name, DependencyKind::Normal),
            );
        }
        self.record_named_extension_member(ObjectKind::TEXT_SEARCH_TEMPLATE, name);
        self
    }
}

impl SchemaFileContext {
    fn is_pinned_template_callback(&self, callback: &OwnershipIdentity) -> bool {
        // PostgreSQL 15–19 pin the bootstrap routines of these signatures.
        // The Snowball callbacks are installed after pinning during initdb.
        !matches!(
            callback.name().name().as_str(),
            "dsnowball_init" | "dsnowball_lexize"
        ) && self
            .exact_routine_definition(callback)
            .is_some_and(|routine| routine.is_builtin_catalog_routine())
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
            BaseParseContext, ExtensionInfoRead, NamedCatalogKind, OwnershipInfoRead, ParseContext,
            TextSearchDictionaryInfoRead, TextSearchTemplateInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{OwnershipIdentity, TypeReference},
        test_helpers::{TestParseContext, schema_creation, search_path::search_path},
    };

    #[test]
    fn template_lifecycle_across_extension_owners() -> testresult::TestResult {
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
             ALTER EXTENSION template_owner ADD TEXT SEARCH TEMPLATE shared;
             ALTER EXTENSION dictionary_owner ADD TEXT SEARCH DICTIONARY public.dep;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "shared");
        let other = FullName::with_schema("other", "shared");
        let dict_name = FullName::with_schema("public", "dep");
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

        let restricted = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "DROP EXTENSION template_owner RESTRICT;",
        )?;
        assert_eq!(restricted.problems().len(), 1);
        assert!(restricted.extension_exists("template_owner"));
        assert!(restricted.extension_exists("dictionary_owner"));
        assert_eq!(
            restricted.extension_membership(&member),
            Some("template_owner")
        );
        assert_eq!(
            restricted.extension_membership(&dict_member),
            Some("dictionary_owner")
        );
        assert!(restricted.text_search_template(&name).is_some());
        assert!(restricted.text_search_dictionary(&dict_name).is_some());
        for identity in [&owner, &dict_owner, &template, &dictionary]
            .into_iter()
            .chain(&callbacks)
        {
            assert_eq!(
                restricted.dependency_targets(identity),
                parent.dependency_targets(identity)
            );
            assert_eq!(
                restricted.direct_dependents(identity),
                parent.direct_dependents(identity)
            );
        }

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
            assert!(removed.dependency_targets(identity).is_empty());
            assert!(removed.direct_dependents(identity).is_empty());
        }
        assert_visible_templates(&removed, &parent, &[&other]);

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
        assert_eq!(recreated.dependency_targets(&template), &[replacement]);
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
        assert_visible_templates(&recreated, &parent, &[&other, &name]);
        assert_eq!(parent.extension_membership(&member), Some("template_owner"));
        assert_eq!(
            parent.extension_membership(&dict_member),
            Some("dictionary_owner")
        );
        assert_normal_edge(&parent, &dictionary, &template);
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
        assert!(catalog.dependency_targets(source).contains(target));
        assert!(
            catalog.direct_dependents(target).iter().any(|edge| {
                edge.dependent() == source && edge.kind() == DependencyKind::Normal
            })
        );
    }

    fn assert_visible_templates(
        catalog: &impl BaseParseContext,
        parent: &impl BaseParseContext,
        expected: &[&FullName],
    ) {
        let mut visible = Vec::new();
        for layer in [catalog as &dyn BaseParseContext, parent] {
            layer.local_named_objects(&mut |kind, name| {
                if matches!(kind, NamedCatalogKind::TextSearchTemplate)
                    && catalog
                        .text_search_template(name)
                        .zip(layer.text_search_template(name))
                        .is_some_and(|(effective, local)| std::ptr::eq(effective, local))
                {
                    visible.push(name.clone());
                }
            });
        }
        visible.sort_by_key(ToString::to_string);
        assert_eq!(visible.iter().collect::<Vec<_>>(), expected);
    }
}
