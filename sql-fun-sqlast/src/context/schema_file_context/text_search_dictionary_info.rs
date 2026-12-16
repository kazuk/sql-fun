use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, TextSearchDictionaryInfoRead, TextSearchDictionaryInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity, TextSearchDictionaryDefinition,
    },
};

impl TextSearchDictionaryInfoRead for SchemaCatalog {
    fn text_search_dictionary(&self, name: &FullName) -> Option<&TextSearchDictionaryDefinition> {
        match self.text_search_dictionaries.get(name) {
            Some(local) => local.as_ref(),
            None => self.base.text_search_dictionary(name),
        }
    }
}

impl TextSearchDictionaryInfoWrite for SchemaFileContext {
    fn register_text_search_dictionary(
        mut self,
        definition: &TextSearchDictionaryDefinition,
    ) -> Self {
        let name = definition.name();
        self.inner
            .catalog
            .text_search_dictionaries
            .insert(name.clone(), Some(definition.clone()));
        let action = DependentTextSearchDictionary::registration(name, DependencyKind::Normal);
        self.register_dependency(
            DependencyIdentity::TextSearchTemplate(definition.template().clone()),
            action.clone(),
        );
        self.inner.catalog.register_namespace(name, action);
        self.record_named_extension_member(ObjectKind::TEXT_SEARCH_DICTIONARY, name);
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchDictionary(FullName);

impl DependentTextSearchDictionary {
    pub(super) fn registration(name: &FullName, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::TextSearchDictionary(name.clone()),
            kind,
            Arc::new(Self(name.clone())),
        )
    }
}

impl CatalogDependent for DependentTextSearchDictionary {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, &self.0);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_dictionaries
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
            SchemaFileContext, TextSearchDictionaryInfoRead, TextSearchTemplateInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{AnalysisError, OwnershipIdentity, TypeReference},
        test_helpers::{TestParseContext, schema_creation, search_path::search_path},
    };

    fn fixture() -> Result<FrozenBaseContext, AnalysisError> {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public", "other"]));
        inventory.setup_type(TypeReference::from_master_type_name("internal"));
        let mut install = schema_creation::apply(
            schema_creation::child(inventory.freeze()),
            "CREATE SCHEMA other;
             CREATE EXTENSION another_extension;
             CREATE FUNCTION public.lexize(internal, internal, internal, internal)
                RETURNS internal AS 'fixture' LANGUAGE C;
             CREATE TEXT SEARCH TEMPLATE public.shared (LEXIZE = public.lexize);
             CREATE TEXT SEARCH TEMPLATE public.replacement (LEXIZE = public.lexize);
             CREATE TEXT SEARCH DICTIONARY other.member (TEMPLATE = public.shared);",
        )?;
        install.enter_extension_script("dictionary_probe", Some("public"));
        let installed = schema_creation::apply(
            install,
            "CREATE TEXT SEARCH DICTIONARY public.member (TEMPLATE = public.shared);",
        )?;
        assert_clean(&installed);
        Ok(installed.freeze())
    }

    #[rstest::rstest]
    #[case::restrict("DROP EXTENSION dictionary_probe RESTRICT;")]
    #[case::cascade("DROP EXTENSION dictionary_probe CASCADE;")]
    fn owner_removal_masks_inherited_dictionary(#[case] drop_sql: &str) -> testresult::TestResult {
        let parent = fixture()?;
        let name = FullName::with_schema("public", "member");
        let other = FullName::with_schema("other", "member");
        let shared = FullName::with_schema("public", "shared");
        let replacement = FullName::with_schema("public", "replacement");
        let dictionary = DependencyIdentity::TextSearchDictionary(name.clone());
        let template = DependencyIdentity::TextSearchTemplate(shared.clone());
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, &name);
        let extension = DependencyIdentity::Extension("dictionary_probe".into());
        let before = parent.direct_dependencies(&dictionary);
        let before_dependents = parent.direct_dependents(&dictionary);
        let before_template = parent.direct_dependents(&template);

        let removed = schema_creation::apply(schema_creation::child(parent.clone()), drop_sql)?;
        assert_clean(&removed);
        assert!(removed.text_search_dictionary(&name).is_none());
        assert!(removed.text_search_template(&shared).is_some());
        assert_eq!(
            removed.text_search_dictionary(&other).unwrap().template(),
            &shared
        );
        assert_eq!(removed.extension_membership(&member), None);
        assert!(removed.dependency_targets(&dictionary).is_empty());
        assert!(removed.direct_dependents(&dictionary).is_empty());
        assert!(removed.direct_dependents(&extension).is_empty());
        assert!(removed.dependency_targets(&extension).is_empty());
        assert_normal_dependency(
            &removed,
            &DependencyIdentity::TextSearchDictionary(other.clone()),
            &template,
        );
        assert_visible(&removed, &[&parent, &removed], std::slice::from_ref(&other));

        let recreated = schema_creation::apply(
            removed,
            "CREATE TEXT SEARCH DICTIONARY public.member (TEMPLATE = public.replacement);",
        )?;
        assert_clean(&recreated);
        assert_eq!(
            recreated.text_search_dictionary(&name).unwrap().template(),
            &replacement
        );
        let replacement = DependencyIdentity::TextSearchTemplate(replacement);
        assert_normal_dependency(&recreated, &dictionary, &replacement);
        assert!(
            recreated
                .direct_dependents(&template)
                .iter()
                .all(|edge| edge.dependent() != &dictionary)
        );
        assert_normal_dependency(
            &recreated,
            &DependencyIdentity::TextSearchDictionary(other.clone()),
            &template,
        );
        assert_eq!(recreated.extension_membership(&member), None);
        assert_visible(
            &recreated,
            &[&parent, &recreated],
            &[other.clone(), name.clone()],
        );

        assert_eq!(
            parent.text_search_dictionary(&name).unwrap().template(),
            &shared
        );
        assert_eq!(
            parent.extension_membership(&member),
            Some("dictionary_probe")
        );
        assert_eq!(parent.direct_dependencies(&dictionary), before);
        assert_eq!(parent.direct_dependents(&dictionary), before_dependents);
        assert_eq!(parent.direct_dependents(&template), before_template);
        assert_visible(&parent, &[&parent], &[other, name]);
        Ok(())
    }

    #[test]
    fn detaching_preserves_dictionary_after_owner_removal() -> testresult::TestResult {
        let parent = fixture()?;
        let name = FullName::with_schema("public", "member");
        let other = FullName::with_schema("other", "member");
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, &name);
        let dictionary = DependencyIdentity::TextSearchDictionary(name.clone());
        let shared = FullName::with_schema("public", "shared");
        let template = DependencyIdentity::TextSearchTemplate(shared.clone());
        let extension = DependencyIdentity::Extension("dictionary_probe".into());

        let detached = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "ALTER EXTENSION dictionary_probe DROP TEXT SEARCH DICTIONARY member;",
        )?;
        assert_clean(&detached);
        assert_eq!(detached.extension_membership(&member), None);
        assert_normal_dependency(&detached, &dictionary, &template);

        let attached = schema_creation::apply(
            detached,
            "ALTER EXTENSION dictionary_probe ADD TEXT SEARCH DICTIONARY public.member;",
        )?;
        assert_clean(&attached);
        assert_eq!(
            attached.extension_membership(&member),
            Some("dictionary_probe")
        );
        assert!(
            attached
                .direct_dependencies(&dictionary)
                .iter()
                .any(|edge| {
                    edge.target() == &extension && edge.kind() == DependencyKind::ExtensionMember
                })
        );

        let detached = schema_creation::apply(
            attached,
            "ALTER EXTENSION dictionary_probe DROP TEXT SEARCH DICTIONARY member;",
        )?;
        assert_clean(&detached);
        let removed = schema_creation::apply(detached, "DROP EXTENSION dictionary_probe;")?;
        assert_clean(&removed);
        assert_eq!(removed.extension_membership(&member), None);
        assert_eq!(
            removed.text_search_dictionary(&name).unwrap().template(),
            &shared
        );
        assert!(removed.direct_dependents(&dictionary).is_empty());
        assert!(removed.direct_dependents(&extension).is_empty());
        assert_normal_dependency(&removed, &dictionary, &template);
        assert_visible(&removed, &[&parent, &removed], &[other, name]);
        assert_eq!(
            parent.extension_membership(&member),
            Some("dictionary_probe")
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::duplicate("ALTER EXTENSION dictionary_probe ADD TEXT SEARCH DICTIONARY member;")]
    #[case::missing("ALTER EXTENSION dictionary_probe ADD TEXT SEARCH DICTIONARY public.absent;")]
    #[case::wrong_owner(
        "ALTER EXTENSION another_extension DROP TEXT SEARCH DICTIONARY public.member;"
    )]
    fn rejected_membership_preserves_child_and_parent(#[case] sql: &str) -> testresult::TestResult {
        let parent = fixture()?;
        let baseline = fixture()?;
        let child = schema_creation::apply(schema_creation::child(parent.clone()), sql)?;
        assert_eq!(child.problems().len(), 1);
        for catalog in [&parent as &dyn BaseParseContext, &child] {
            for name in [
                FullName::with_schema("public", "member"),
                FullName::with_schema("other", "member"),
                FullName::with_schema("public", "absent"),
            ] {
                assert_eq!(
                    catalog
                        .text_search_dictionary(&name)
                        .map(|item| item.template()),
                    baseline
                        .text_search_dictionary(&name)
                        .map(|item| item.template()),
                );
                let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, &name);
                assert_eq!(
                    catalog.extension_membership(&member),
                    baseline.extension_membership(&member)
                );
                assert_same_edges(
                    catalog,
                    &baseline,
                    &DependencyIdentity::TextSearchDictionary(name),
                );
            }
            for identity in [
                DependencyIdentity::Extension("dictionary_probe".into()),
                DependencyIdentity::Extension("another_extension".into()),
                DependencyIdentity::TextSearchTemplate(FullName::with_schema("public", "shared")),
            ] {
                assert_same_edges(catalog, &baseline, &identity);
            }
        }
        Ok(())
    }

    fn assert_clean(context: &SchemaFileContext) {
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    fn assert_same_edges(
        catalog: &dyn BaseParseContext,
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

    fn assert_normal_dependency(
        catalog: &impl BaseParseContext,
        dictionary: &DependencyIdentity,
        template: &DependencyIdentity,
    ) {
        let DependencyIdentity::TextSearchDictionary(name) = dictionary else {
            unreachable!()
        };
        assert_eq!(
            catalog.dependency_targets(dictionary),
            &[
                template.clone(),
                DependencyIdentity::Schema(name.schema().unwrap().as_str().into())
            ]
        );
        let edges = catalog.direct_dependencies(dictionary);
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].kind(), DependencyKind::Normal);
        assert!(catalog.direct_dependents(template).contains(&edges[0]));
    }

    fn assert_visible(
        catalog: &impl BaseParseContext,
        layers: &[&dyn BaseParseContext],
        expected: &[FullName],
    ) {
        let mut visible = Vec::new();
        for layer in layers {
            layer.local_named_objects(&mut |kind, name| {
                if matches!(kind, NamedCatalogKind::TextSearchDictionary)
                    && catalog
                        .text_search_dictionary(name)
                        .zip(layer.text_search_dictionary(name))
                        .is_some_and(|(effective, local)| std::ptr::eq(effective, local))
                {
                    visible.push(name.clone());
                }
            });
        }
        visible.sort_by_key(ToString::to_string);
        let mut expected = expected.to_vec();
        expected.sort_by_key(ToString::to_string);
        assert_eq!(visible, expected);
    }
}
