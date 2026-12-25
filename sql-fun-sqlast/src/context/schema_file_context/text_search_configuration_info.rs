use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, TextSearchConfigurationInfoRead, TextSearchConfigurationInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ExtensionMembershipChange, OwnershipIdentity,
        TextSearchConfigurationDefinition, TextSearchConfigurationId,
    },
};

impl TextSearchConfigurationInfoRead for SchemaCatalog {
    fn text_search_configuration_key(&self, id: TextSearchConfigurationId) -> Option<&FullName> {
        // #1840 will replace this existing local ID scan with a layered map lookup.
        if let Some((key, _)) = self
            .text_search_configurations
            .iter()
            .find(|(_, entry)| entry.as_ref().is_some_and(|value| value.id() == id))
        {
            return Some(key);
        }
        let key = self.base.text_search_configuration_key(id)?;
        if self.text_search_configurations.contains_key(key) {
            return None;
        }
        Some(key)
    }

    fn text_search_configuration_by_id(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<&TextSearchConfigurationDefinition> {
        self.text_search_configuration(self.text_search_configuration_key(id)?)
    }

    fn text_search_configuration(
        &self,
        name: &FullName,
    ) -> Option<&TextSearchConfigurationDefinition> {
        match self.text_search_configurations.get(name) {
            Some(local) => local.as_ref(),
            None => self.base.text_search_configuration(name),
        }
    }
}

impl TextSearchConfigurationInfoWrite for SchemaFileContext {
    fn update_text_search_configuration(
        mut self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let catalog = &mut self.inner.catalog;
        let previous = catalog
            .text_search_configuration(definition.name())
            .map(|entry| entry.mappings().dictionaries())
            .unwrap_or_default();
        let current = definition.mappings().dictionaries();
        for dictionary in current.removed_since(&previous) {
            catalog.unregister_dependency(
                &DependencyIdentity::TextSearchDictionary(dictionary.clone()),
                &DependencyIdentity::TextSearchConfiguration(definition.id()),
            );
        }
        for dictionary in current.added_since(&previous) {
            catalog.register_dependency(
                DependencyIdentity::TextSearchDictionary(dictionary.clone()),
                DependentTextSearchConfiguration::registration(definition, DependencyKind::Normal),
            );
        }
        catalog
            .text_search_configurations
            .insert(definition.name().clone(), Some(definition.clone()));
        self
    }

    fn register_text_search_configuration(
        mut self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let definition = definition.for_snapshot(self.inner.builtin_snapshot);
        let name = definition.name().clone();
        self = self.update_text_search_configuration(&definition);
        self.inner.catalog.register_namespace(
            definition.schema_id(),
            DependentTextSearchConfiguration::registration(&definition, DependencyKind::Normal),
        );
        self.record_named_extension_member(ObjectKind::TEXT_SEARCH_CONFIGURATION, &name);
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchConfiguration {
    id: TextSearchConfigurationId,
    protected: bool,
}

impl DependentTextSearchConfiguration {
    pub(super) fn registration(
        definition: &TextSearchConfigurationDefinition,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::TextSearchConfiguration(definition.id()),
            kind,
            Arc::new(Self {
                id: definition.id(),
                protected: definition.is_protected(),
            }),
        )
    }
}

impl CatalogDependent for DependentTextSearchConfiguration {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        !self.protected
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(definition) = context.text_search_configuration_by_id(self.id) else {
            return Ok(());
        };
        let name = definition.name().clone();
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_CONFIGURATION, &name);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_configurations
            .insert(name, None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::context::OwnershipInfoRead;
    use crate::{
        context::{
            BaseParseContext, ParseContext, TextSearchConfigurationInfoRead,
            dependency::DependencyIdentity,
        },
        names::FullName,
        test_helpers::schema_creation::{apply, child, postgres},
    };

    #[test]
    fn inherited_membership_and_recreation_keep_distinct_identities() -> testresult::TestResult {
        let parent = postgres(
            "CREATE EXTENSION owner_probe;
            CREATE EXTENSION other_probe;
            CREATE TEXT SEARCH CONFIGURATION public.src (PARSER = missing.parser);
            CREATE TEXT SEARCH CONFIGURATION public.snapshot (COPY = public.src);
            ALTER EXTENSION owner_probe ADD TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "src");
        let old = parent.text_search_configuration(&name).unwrap();
        let member = DependencyIdentity::TextSearchConfiguration(old.id());
        let owner = DependencyIdentity::Extension("owner_probe".into());
        let edges = parent.direct_dependencies(&member);
        assert_eq!(edges.len(), 2);
        assert_eq!(parent.direct_dependents(&owner), edges[1..]);
        let reverse = parent.direct_dependents(&member);
        assert_eq!(reverse.len(), 1);
        assert_eq!(parent.direct_dependencies(&owner), reverse);

        let failed = apply(
            child(parent.clone()),
            "ALTER EXTENSION other_probe ADD TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(!failed.problems().is_empty());
        assert_eq!(failed.direct_dependencies(&member), edges);
        assert_eq!(failed.direct_dependents(&owner), edges[1..]);
        assert_eq!(failed.direct_dependents(&member), reverse);

        let detached = apply(
            child(parent.clone()),
            "ALTER EXTENSION owner_probe DROP TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(detached.problems().is_empty());
        assert_eq!(
            detached.text_search_configuration(&name).unwrap().id(),
            old.id()
        );
        assert_eq!(
            detached.dependency_targets(&member),
            &[DependencyIdentity::Schema(
                detached.schema_id("public").unwrap()
            )]
        );
        assert!(detached.direct_dependents(&owner).is_empty());
        assert!(detached.direct_dependents(&member).is_empty());

        let removed = apply(
            child(parent.clone()),
            "DROP EXTENSION owner_probe RESTRICT;",
        )?;
        assert!(removed.problems().is_empty());
        assert!(removed.text_search_configuration(&name).is_none());
        assert!(removed.direct_dependencies(&member).is_empty());
        assert!(removed.direct_dependents(&owner).is_empty());
        assert!(removed.direct_dependents(&member).is_empty());
        let recreated = apply(
            removed,
            "CREATE TEXT SEARCH CONFIGURATION public.src (COPY = public.snapshot);",
        )?;
        assert!(recreated.problems().is_empty());
        assert_ne!(
            recreated.text_search_configuration(&name).unwrap().id(),
            old.id()
        );
        assert!(
            recreated
                .text_search_configuration_by_id(old.id())
                .is_none()
        );
        assert_eq!(
            parent
                .text_search_configuration_by_id(old.id())
                .unwrap()
                .id(),
            old.id()
        );
        assert_eq!(
            parent.text_search_configuration(&name).unwrap().id(),
            old.id()
        );
        assert_eq!(parent.direct_dependencies(&member), edges);
        Ok(())
    }
}
