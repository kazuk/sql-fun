use crate::context::{DeletedCatalogBinding, FrozenCatalogAccess};
use std::sync::Arc;

use crate::{
    catalog_objects::TextSearchDictionary,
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
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity,
        TextSearchDictionaryDefinition, TextSearchDictionaryId,
    },
};

impl TextSearchDictionaryInfoRead for SchemaCatalog {
    fn frozen_visit_local_text_search_dictionaries(
        &self,
        _access: FrozenCatalogAccess,
        visit: &mut dyn FnMut(&TextSearchDictionary),
    ) {
        #[cfg(not(test))]
        self.text_search_dictionaries.visit_local(visit);
        #[cfg(test)]
        let _ = visit;
    }

    fn frozen_dictionary_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&TextSearchDictionary> {
        self.text_search_dictionaries.frozen_dictionary_binding(key)
    }

    fn frozen_deleted_dictionary_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchDictionary>> {
        self.text_search_dictionaries
            .frozen_deleted_dictionary_binding(key)
    }

    fn frozen_dictionary_key(
        &self,
        _access: FrozenCatalogAccess,
        id: TextSearchDictionaryId,
    ) -> Option<&FullName> {
        self.text_search_dictionaries.frozen_dictionary_key(id)
    }

    fn text_search_dictionary_by_id(
        &self,
        id: TextSearchDictionaryId,
    ) -> Option<&TextSearchDictionary> {
        self.text_search_dictionaries.by_id(id)
    }

    fn text_search_dictionary(&self, name: &FullName) -> Option<&TextSearchDictionary> {
        self.text_search_dictionaries.get(name)
    }
}

impl TextSearchDictionaryInfoWrite for SchemaFileContext {
    fn register_text_search_dictionary(
        mut self,
        definition: &TextSearchDictionaryDefinition,
    ) -> Self {
        let dictionary = TextSearchDictionary::from_definition(definition, &self);
        let name = dictionary.name();
        self.inner
            .catalog
            .text_search_dictionaries
            .insert(&dictionary);
        let action =
            DependentTextSearchDictionary::registration(dictionary.id(), DependencyKind::Normal);
        self.register_dependency(
            DependencyIdentity::TextSearchTemplate(dictionary.template_id()),
            action.clone(),
        );
        self.inner.catalog.register_namespace(name, action);
        self.record_extension_member(&OwnershipIdentity::TextSearchDictionary(dictionary.id()));
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchDictionary(TextSearchDictionaryId);

impl DependentTextSearchDictionary {
    pub(super) fn registration(
        id: TextSearchDictionaryId,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::TextSearchDictionary(id),
            kind,
            Arc::new(Self(id)),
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
        let member = OwnershipIdentity::TextSearchDictionary(self.0);
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_dictionaries
            .remove(self.0, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::context::{SearchPathWrite, dependency::DependencyInfoRead};
    use std::path::Path;

    use crate::{
        StringSpan,
        context::{
            BaseParseContext, ExtensionInfoRead, FrozenBaseContext, ParseContext,
            SchemaFileContext, TextSearchDictionaryInfoRead, TextSearchTemplateInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{AnalysisError, OwnershipIdentity, TypeReference},
        test_helpers,
        test_helpers::{TestParseContext, search_path},
    };

    fn fixture() -> Result<FrozenBaseContext, AnalysisError> {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public", "other"]));
        inventory.setup_type(TypeReference::from_master_type_name("internal"));
        let mut install = test_helpers::apply(
            test_helpers::schema_creation_child(inventory.freeze()),
            "CREATE SCHEMA other;
             CREATE EXTENSION another_extension;
             CREATE FUNCTION public.lexize(internal, internal, internal, internal)
                RETURNS internal AS 'fixture' LANGUAGE C;
             CREATE TEXT SEARCH TEMPLATE public.shared (LEXIZE = public.lexize);
             CREATE TEXT SEARCH TEMPLATE public.replacement (LEXIZE = public.lexize);
             CREATE TEXT SEARCH DICTIONARY other.member (TEMPLATE = public.shared);",
        )?;
        install.enter_extension_script("dictionary_probe", Some("public"));
        let installed = test_helpers::apply(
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
        let old_id = parent.text_search_dictionary(&name).unwrap().id();
        let other_id = parent.text_search_dictionary(&other).unwrap().id();
        let dictionary = DependencyIdentity::TextSearchDictionary(old_id);
        let template = DependencyIdentity::TextSearchTemplate(
            parent.text_search_template(&shared).unwrap().id(),
        );
        let member = OwnershipIdentity::TextSearchDictionary(old_id);
        let extension = test_helpers::extension_identity(&parent, "dictionary_probe");
        let before = parent.direct_dependencies(&dictionary);
        let before_dependents = parent.direct_dependents(&dictionary);
        let before_template = parent.direct_dependents(&template);

        let prefix = "-- remove inherited dictionary\n";
        let removed = test_helpers::apply_located_ownership_sql(
            test_helpers::schema_creation_child(parent.clone()),
            &format!("{prefix}{drop_sql}"),
            drop_sql,
        )?;
        assert_clean(&removed);
        let (deleted, source) = removed
            .inner
            .catalog
            .text_search_dictionaries
            .deleted(&name)
            .unwrap();
        assert_eq!(deleted.id(), old_id);
        assert_eq!(deleted.name(), &name);
        assert_eq!(
            deleted.template_id(),
            parent.text_search_template(&shared).unwrap().id()
        );
        let source = source.as_ref().unwrap();
        assert_eq!(source.source_path(), Path::new("creation.sql"));
        assert_eq!(
            source.span(),
            &StringSpan::new(prefix.len(), drop_sql.len())
        );
        assert!(removed.text_search_dictionary(&name).is_none());
        assert!(removed.text_search_template(&shared).is_some());
        assert_eq!(
            removed
                .text_search_template_by_id(
                    removed
                        .text_search_dictionary(&other)
                        .unwrap()
                        .template_id()
                )
                .unwrap()
                .name(),
            &shared
        );
        assert_eq!(removed.extension_membership(&member), None);
        assert!(removed.dependency_targets(&dictionary).is_empty());
        assert!(removed.direct_dependents(&dictionary).is_empty());
        assert!(removed.direct_dependents(&extension).is_empty());
        assert!(removed.dependency_targets(&extension).is_empty());
        assert_normal_dependency(
            &removed,
            &DependencyIdentity::TextSearchDictionary(other_id),
            &template,
        );
        assert_visible(&removed, std::slice::from_ref(&other));

        let recreated = test_helpers::apply(
            removed,
            "CREATE TEXT SEARCH DICTIONARY public.member (TEMPLATE = public.replacement);",
        )?;
        assert_clean(&recreated);
        assert_eq!(
            recreated
                .text_search_template_by_id(
                    recreated
                        .text_search_dictionary(&name)
                        .unwrap()
                        .template_id()
                )
                .unwrap()
                .name(),
            &replacement
        );
        let replacement = DependencyIdentity::TextSearchTemplate(
            recreated.text_search_template(&replacement).unwrap().id(),
        );
        let new_id = recreated.text_search_dictionary(&name).unwrap().id();
        assert_ne!(new_id, old_id);
        assert!(
            recreated
                .inner
                .catalog
                .text_search_dictionaries
                .deleted(&name)
                .is_none()
        );
        assert!(recreated.text_search_dictionary_by_id(old_id).is_none());
        assert!(recreated.dependency_targets(&dictionary).is_empty());
        assert_normal_dependency(
            &recreated,
            &DependencyIdentity::TextSearchDictionary(new_id),
            &replacement,
        );
        assert_eq!(
            recreated.extension_membership(&OwnershipIdentity::TextSearchDictionary(new_id)),
            None
        );
        assert!(
            recreated
                .direct_dependents(&template)
                .iter()
                .all(|edge| edge.dependent() != &dictionary)
        );
        assert_normal_dependency(
            &recreated,
            &DependencyIdentity::TextSearchDictionary(other_id),
            &template,
        );
        assert_eq!(recreated.extension_membership(&member), None);
        assert_visible(&recreated, &[other.clone(), name.clone()]);

        assert_eq!(
            parent
                .text_search_template_by_id(
                    parent.text_search_dictionary(&name).unwrap().template_id()
                )
                .unwrap()
                .name(),
            &shared
        );
        assert_eq!(
            parent.extension_membership(&member),
            Some("dictionary_probe")
        );
        assert_eq!(parent.direct_dependencies(&dictionary), before);
        assert_eq!(parent.direct_dependents(&dictionary), before_dependents);
        assert_eq!(parent.direct_dependents(&template), before_template);
        assert_visible(&parent, &[other, name]);
        Ok(())
    }

    #[test]
    fn detaching_preserves_dictionary_after_owner_removal() -> testresult::TestResult {
        let parent = fixture()?;
        let name = FullName::with_schema("public", "member");
        let other = FullName::with_schema("other", "member");
        let member = OwnershipIdentity::TextSearchDictionary(
            parent.text_search_dictionary(&name).unwrap().id(),
        );
        let dictionary = DependencyIdentity::TextSearchDictionary(
            parent.text_search_dictionary(&name).unwrap().id(),
        );
        let shared = FullName::with_schema("public", "shared");
        let template = DependencyIdentity::TextSearchTemplate(
            parent.text_search_template(&shared).unwrap().id(),
        );
        let extension = test_helpers::extension_identity(&parent, "dictionary_probe");

        let detached = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER EXTENSION dictionary_probe DROP TEXT SEARCH DICTIONARY member;",
        )?;
        assert_clean(&detached);
        assert_eq!(detached.extension_membership(&member), None);
        assert_normal_dependency(&detached, &dictionary, &template);

        let attached = test_helpers::apply(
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

        let detached = test_helpers::apply(
            attached,
            "ALTER EXTENSION dictionary_probe DROP TEXT SEARCH DICTIONARY member;",
        )?;
        assert_clean(&detached);
        let removed = test_helpers::apply(detached, "DROP EXTENSION dictionary_probe;")?;
        assert_clean(&removed);
        assert_eq!(removed.extension_membership(&member), None);
        assert_eq!(
            removed
                .text_search_template_by_id(
                    removed.text_search_dictionary(&name).unwrap().template_id()
                )
                .unwrap()
                .name(),
            &shared
        );
        assert!(removed.direct_dependents(&dictionary).is_empty());
        assert!(removed.direct_dependents(&extension).is_empty());
        assert_normal_dependency(&removed, &dictionary, &template);
        assert_visible(&removed, &[other, name]);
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
        let baseline = parent.clone();
        let child = test_helpers::apply(test_helpers::schema_creation_child(parent.clone()), sql)?;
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
                        .map(|item| item.template_id()),
                    baseline
                        .text_search_dictionary(&name)
                        .map(|item| item.template_id()),
                );
                let Some(definition) = parent.text_search_dictionary(&name) else {
                    continue;
                };
                let member = OwnershipIdentity::TextSearchDictionary(definition.id());
                assert_eq!(
                    catalog.extension_membership(&member),
                    baseline.extension_membership(&member)
                );
                assert_same_edges(
                    catalog,
                    &baseline,
                    &DependencyIdentity::TextSearchDictionary(definition.id()),
                );
            }
            for identity in [
                test_helpers::extension_identity(&parent, "dictionary_probe"),
                test_helpers::extension_identity(&parent, "another_extension"),
                DependencyIdentity::TextSearchTemplate(
                    parent
                        .text_search_template(&FullName::with_schema("public", "shared"))
                        .unwrap()
                        .id(),
                ),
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
        let DependencyIdentity::TextSearchDictionary(id) = dictionary else {
            unreachable!()
        };
        assert_eq!(
            catalog.dependency_targets(dictionary),
            &[
                template.clone(),
                DependencyIdentity::Schema(
                    catalog
                        .text_search_dictionary_by_id(*id)
                        .unwrap()
                        .name()
                        .schema()
                        .unwrap()
                        .as_str()
                        .into()
                )
            ]
        );
        let edges = catalog.direct_dependencies(dictionary);
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].kind(), DependencyKind::Normal);
        assert!(catalog.direct_dependents(template).contains(&edges[0]));
    }

    fn assert_visible(catalog: &impl BaseParseContext, expected: &[FullName]) {
        for name in expected {
            assert!(catalog.text_search_dictionary(name).is_some());
        }
    }
}
