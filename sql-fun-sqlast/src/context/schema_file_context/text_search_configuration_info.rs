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
        TextSearchConfigurationDefinition,
    },
};

impl TextSearchConfigurationInfoRead for SchemaCatalog {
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
    fn register_text_search_configuration(
        mut self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let definition = definition.for_snapshot(self.inner.builtin_snapshot);
        let name = definition.name().clone();
        self.inner
            .catalog
            .text_search_configurations
            .insert(name.clone(), Some(definition));
        self.record_named_extension_member(ObjectKind::TEXT_SEARCH_CONFIGURATION, &name);
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchConfiguration(TextSearchConfigurationDefinition);

impl DependentTextSearchConfiguration {
    pub(super) fn registration(
        name: &TextSearchConfigurationDefinition,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::TextSearchConfiguration(name.clone()),
            kind,
            Arc::new(Self(name.clone())),
        )
    }
}

impl CatalogDependent for DependentTextSearchConfiguration {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        !self.0.is_protected()
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(ObjectKind::TEXT_SEARCH_CONFIGURATION, self.0.name());
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_configurations
            .insert(self.0.name().clone(), None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
        let member = DependencyIdentity::TextSearchConfiguration(old.clone());
        let owner = DependencyIdentity::Extension("owner_probe".into());
        let edges = parent.direct_dependencies(&member);
        assert_eq!(edges.len(), 1);
        assert_eq!(parent.direct_dependents(&owner), edges);
        let reverse = parent.direct_dependents(&member);
        assert_eq!(reverse.len(), 1);
        assert_eq!(parent.direct_dependencies(&owner), reverse);

        let failed = apply(
            child(parent.clone()),
            "ALTER EXTENSION other_probe ADD TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(!failed.problems().is_empty());
        assert_eq!(failed.direct_dependencies(&member), edges);
        assert_eq!(failed.direct_dependents(&owner), edges);
        assert_eq!(failed.direct_dependents(&member), reverse);

        let detached = apply(
            child(parent.clone()),
            "ALTER EXTENSION owner_probe DROP TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(detached.problems().is_empty());
        assert_eq!(detached.text_search_configuration(&name), Some(old));
        assert!(detached.direct_dependencies(&member).is_empty());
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
        assert_ne!(recreated.text_search_configuration(&name).unwrap(), old);
        assert_eq!(parent.text_search_configuration(&name), Some(old));
        assert_eq!(parent.direct_dependencies(&member), edges);
        Ok(())
    }
}
