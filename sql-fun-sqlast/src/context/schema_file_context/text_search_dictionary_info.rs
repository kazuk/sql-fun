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
        self.register_dependency(
            DependencyIdentity::TextSearchTemplate(definition.template().clone()),
            DependentTextSearchDictionary::registration(name, DependencyKind::Normal),
        );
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

    #[test]
    fn extension_removal_masks_dictionary_and_cleans_dependency_indexes() -> testresult::TestResult
    {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public", "other"]));
        inventory.setup_type(TypeReference::from_master_type_name("internal"));
        let mut install = schema_creation::apply(
            schema_creation::child(inventory.freeze()),
            "CREATE SCHEMA other;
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
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let parent = installed.freeze();

        let name = FullName::with_schema("public", "member");
        let other = FullName::with_schema("other", "member");
        let shared = FullName::with_schema("public", "shared");
        let replacement = FullName::with_schema("public", "replacement");
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_DICTIONARY, &name);
        let dictionary = DependencyIdentity::TextSearchDictionary(name.clone());
        let template = DependencyIdentity::TextSearchTemplate(shared.clone());
        let extension = DependencyIdentity::Extension("dictionary_probe".into());
        assert_eq!(
            parent.extension_membership(&member),
            Some("dictionary_probe")
        );
        assert!(
            parent.direct_dependencies(&dictionary).iter().any(|edge| {
                edge.target() == &template && edge.kind() == DependencyKind::Normal
            })
        );
        assert!(parent.direct_dependencies(&dictionary).iter().any(|edge| {
            edge.target() == &extension && edge.kind() == DependencyKind::ExtensionMember
        }));

        let child =
            reject_duplicate_and_detach(&parent, &member, &dictionary, &template, &extension)?;

        let child = schema_creation::apply(
            child,
            "ALTER EXTENSION dictionary_probe ADD TEXT SEARCH DICTIONARY public.member;
             DROP EXTENSION dictionary_probe CASCADE;",
        )?;
        assert_eq!(child.problems().len(), 1);
        assert!(child.text_search_dictionary(&name).is_none());
        assert!(child.text_search_dictionary(&other).is_some());
        assert!(child.text_search_template(&shared).is_some());
        assert!(child.direct_dependencies(&dictionary).is_empty());
        assert!(child.direct_dependents(&dictionary).is_empty());
        assert!(child.direct_dependents(&extension).is_empty());
        assert!(
            child
                .direct_dependents(&template)
                .iter()
                .all(|edge| edge.dependent() != &dictionary)
        );
        assert!(!has_local_dictionary(&child, &name));

        let child = schema_creation::apply(
            child,
            "CREATE TEXT SEARCH DICTIONARY public.member (TEMPLATE = public.replacement);",
        )?;
        assert_eq!(child.problems().len(), 1);
        assert!(has_local_dictionary(&child, &name));
        assert_eq!(
            child.text_search_dictionary(&name).unwrap().template(),
            &replacement
        );
        let replacement = DependencyIdentity::TextSearchTemplate(replacement);
        assert_eq!(
            child.dependency_targets(&dictionary),
            std::slice::from_ref(&replacement)
        );
        assert_eq!(
            child.direct_dependencies(&dictionary),
            child.direct_dependents(&replacement)
        );
        assert!(
            child
                .direct_dependents(&template)
                .iter()
                .all(|edge| edge.dependent() != &dictionary)
        );
        assert_eq!(child.extension_membership(&member), None);
        assert_eq!(
            parent.extension_membership(&member),
            Some("dictionary_probe")
        );
        assert_eq!(
            parent.text_search_dictionary(&name).unwrap().template(),
            &shared
        );
        assert!(has_local_dictionary(&parent, &name));
        Ok(())
    }
    fn reject_duplicate_and_detach(
        parent: &FrozenBaseContext,
        member: &OwnershipIdentity,
        dictionary: &DependencyIdentity,
        template: &DependencyIdentity,
        extension: &DependencyIdentity,
    ) -> Result<SchemaFileContext, AnalysisError> {
        let child = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "ALTER EXTENSION dictionary_probe ADD TEXT SEARCH DICTIONARY member;",
        )?;
        assert_eq!(child.problems().len(), 1);
        assert_eq!(
            child.direct_dependencies(dictionary),
            parent.direct_dependencies(dictionary)
        );
        assert_eq!(
            child.direct_dependents(extension),
            parent.direct_dependents(extension)
        );
        assert_eq!(child.extension_membership(member), Some("dictionary_probe"));

        let child = schema_creation::apply(
            child,
            "ALTER EXTENSION dictionary_probe DROP TEXT SEARCH DICTIONARY member;",
        )?;
        assert_eq!(child.problems().len(), 1);
        assert_eq!(child.extension_membership(member), None);
        assert_eq!(
            child
                .text_search_dictionary(member.name())
                .unwrap()
                .template(),
            parent
                .text_search_dictionary(member.name())
                .unwrap()
                .template()
        );
        assert_eq!(
            child.dependency_targets(dictionary),
            std::slice::from_ref(template)
        );
        assert_eq!(
            child.direct_dependents(template),
            parent.direct_dependents(template)
        );
        assert!(child.direct_dependents(extension).is_empty());

        Ok(child)
    }

    fn has_local_dictionary(catalog: &impl BaseParseContext, name: &FullName) -> bool {
        let mut found = false;
        catalog.local_named_objects(&mut |kind, candidate| {
            found |= matches!(kind, NamedCatalogKind::TextSearchDictionary) && candidate == name;
        });
        found
    }
}
