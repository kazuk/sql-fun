use crate::context::{DeletedCatalogBinding, FrozenCatalogAccess};
use std::sync::Arc;

use crate::{
    catalog_objects::TextSearchConfiguration,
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
        AnalysisError, DictionaryReferences, ExtensionMembershipChange, OwnershipIdentity,
        TextSearchConfigurationDefinition, TextSearchConfigurationId,
    },
};

impl TextSearchConfigurationInfoRead for SchemaCatalog {
    fn frozen_configuration_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&TextSearchConfiguration> {
        self.text_search_configurations
            .frozen_configuration_binding(key)
    }

    fn frozen_deleted_configuration_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchConfiguration>> {
        self.text_search_configurations
            .frozen_deleted_configuration_binding(key)
    }

    fn frozen_configuration_key(
        &self,
        _access: FrozenCatalogAccess,
        id: TextSearchConfigurationId,
    ) -> Option<&FullName> {
        self.text_search_configurations.frozen_configuration_key(id)
    }

    fn text_search_configuration_binding(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<(&FullName, &TextSearchConfiguration)> {
        self.text_search_configurations.by_id(id)
    }

    fn text_search_configuration(&self, name: &FullName) -> Option<&TextSearchConfiguration> {
        self.text_search_configurations.get(name)
    }
}

impl TextSearchConfigurationInfoWrite for SchemaFileContext {
    fn update_text_search_configuration(
        mut self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let catalog = &self.inner.catalog;
        let Some((name, previous)) = catalog.text_search_configuration_binding(definition.id())
        else {
            return self;
        };
        let name = name.clone();
        let definition = previous.updated_from_definition(definition);
        let previous = previous.mappings().dictionaries();
        let catalog = &mut self.inner.catalog;
        catalog.update_configuration_dependencies(&definition, &previous);
        catalog.text_search_configurations.insert(&name, definition);
        self
    }

    fn register_text_search_configuration(
        mut self,
        name: &FullName,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let mut definition = TextSearchConfiguration::from_definition(definition, &self);
        definition.protect_snapshot(name, self.inner.builtin_snapshot);
        let catalog = &mut self.inner.catalog;
        catalog.update_configuration_dependencies(&definition, &Default::default());
        catalog.register_dependency(
            DependencyIdentity::text_search_parser(definition.parser()),
            DependentTextSearchConfiguration::registration(&definition, DependencyKind::Normal),
        );
        let member = OwnershipIdentity::TextSearchConfiguration(definition.id());
        catalog.register_namespace(
            name,
            DependentTextSearchConfiguration::registration(&definition, DependencyKind::Normal),
        );
        catalog.text_search_configurations.insert(name, definition);
        self.record_extension_member(&member);
        self
    }
}

impl SchemaCatalog {
    fn update_configuration_dependencies(
        &mut self,
        definition: &TextSearchConfiguration,
        previous: &DictionaryReferences,
    ) {
        let current = definition.mappings().dictionaries();
        for dictionary in current.removed_since(previous) {
            self.unregister_dependency(
                &DependencyIdentity::TextSearchDictionary(*dictionary),
                &DependencyIdentity::TextSearchConfiguration(definition.id()),
            );
        }
        for dictionary in current.added_since(previous) {
            self.register_dependency(
                DependencyIdentity::TextSearchDictionary(*dictionary),
                DependentTextSearchConfiguration::registration(definition, DependencyKind::Normal),
            );
        }
    }
}

#[derive(Debug)]
pub(super) struct DependentTextSearchConfiguration {
    id: TextSearchConfigurationId,
    protected: bool,
}

impl DependentTextSearchConfiguration {
    pub(super) fn registration(
        definition: &TextSearchConfiguration,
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
        let member = OwnershipIdentity::TextSearchConfiguration(self.id);
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .text_search_configurations
            .remove(self.id, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            ExtensionInfoRead, ParseContext, TextSearchConfigurationInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::FullName,
        sem::OwnershipIdentity,
        test_helpers,
        test_helpers::{
            apply, mapping_context, postgres, schema_creation_child as child,
            with_mapping_dictionaries,
        },
    };

    #[test]
    fn inherited_membership_and_recreation_keep_distinct_identities() -> testresult::TestResult {
        let parent = postgres(
            "CREATE EXTENSION owner_probe;
            CREATE EXTENSION other_probe;
            CREATE TEXT SEARCH PARSER public.opaque (START = a, GETTOKEN = b, END = c, LEXTYPES = d);
             CREATE TEXT SEARCH CONFIGURATION public.src (PARSER = public.opaque);
            CREATE TEXT SEARCH CONFIGURATION public.snapshot (COPY = public.src);
            ALTER EXTENSION owner_probe ADD TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "src");
        let old = parent.text_search_configuration(&name).unwrap();
        let copy = parent
            .text_search_configuration(&FullName::with_schema("public", "snapshot"))
            .unwrap();
        assert_eq!(copy.parser(), old.parser());
        let member = DependencyIdentity::TextSearchConfiguration(old.id());
        let owner = test_helpers::extension_identity(&parent, "owner_probe");
        let edges = parent.direct_dependencies(&member);
        assert_eq!(edges.len(), 3);
        assert_eq!(parent.direct_dependents(&owner), edges[2..]);
        let reverse = parent.direct_dependents(&member);
        assert_eq!(reverse.len(), 1);
        assert_eq!(parent.direct_dependencies(&owner), reverse);

        let failed = apply(
            child(parent.clone()),
            "ALTER EXTENSION other_probe ADD TEXT SEARCH CONFIGURATION public.src;",
        )?;
        assert!(!failed.problems().is_empty());
        assert_eq!(failed.direct_dependencies(&member), edges);
        assert_eq!(failed.direct_dependents(&owner), edges[2..]);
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
            &[
                DependencyIdentity::text_search_parser(old.parser()),
                DependencyIdentity::Schema("public".into())
            ]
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

    #[test]
    fn extension_membership_follows_inherited_schema_renames() -> testresult::TestResult {
        let parent = apply(
            with_mapping_dictionaries(mapping_context())?,
            "CREATE SCHEMA src;
             CREATE EXTENSION owner_probe;
             CREATE TEXT SEARCH PARSER public.opaque (START = a, GETTOKEN = b, END = c, LEXTYPES = d);
             CREATE TEXT SEARCH CONFIGURATION src.cfg (PARSER = public.opaque);
             ALTER TEXT SEARCH CONFIGURATION src.cfg ADD MAPPING FOR word WITH public.d, public.e;
             CREATE TEXT SEARCH CONFIGURATION public.snapshot (COPY = src.cfg);
             ALTER EXTENSION owner_probe ADD TEXT SEARCH CONFIGURATION src.cfg;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let old = FullName::with_schema("src", "cfg");
        let middle = FullName::with_schema("middle", "cfg");
        let new = FullName::with_schema("dst", "cfg");
        let original = parent.text_search_configuration(&old).unwrap();
        let id = original.id();
        let member = OwnershipIdentity::TextSearchConfiguration(id);
        let dependency = DependencyIdentity::TextSearchConfiguration(id);
        assert_eq!(parent.extension_membership_history(&member).len(), 1);

        let first = apply(child(parent.clone()), "ALTER SCHEMA src RENAME TO middle;")?;
        assert!(first.problems().is_empty(), "{:?}", first.problems());
        assert!(first.text_search_configuration(&old).is_none());
        assert_eq!(member.catalog_name(&first), Some(middle.clone()));
        assert_eq!(first.extension_membership_history(&member).len(), 1);
        assert_eq!(first.extension_membership(&member), Some("owner_probe"));

        let moved = apply(
            child(first.freeze()),
            "ALTER SCHEMA middle RENAME TO dst;
             CREATE SCHEMA src;
             CREATE TEXT SEARCH CONFIGURATION src.cfg (COPY = public.snapshot);
             ALTER TEXT SEARCH CONFIGURATION dst.cfg ALTER MAPPING FOR word WITH public.e, public.d;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert!(moved.text_search_configuration(&middle).is_none());
        assert_eq!(member.catalog_name(&moved), Some(new.clone()));
        assert_eq!(moved.extension_membership_history(&member).len(), 1);
        assert_eq!(moved.extension_membership(&member), Some("owner_probe"));
        assert!(
            moved
                .dependency_targets(&dependency)
                .contains(&DependencyIdentity::Schema("dst".into()))
        );
        assert_eq!(
            moved.text_search_configuration(&new).unwrap().parser(),
            original.parser()
        );
        let replacement = moved.text_search_configuration(&old).unwrap().id();
        assert_ne!(replacement, id);
        let replacement_member = OwnershipIdentity::TextSearchConfiguration(replacement);
        assert!(
            moved
                .extension_membership_history(&replacement_member)
                .is_empty()
        );

        let moved = moved.freeze();
        let detached = apply(
            child(moved.clone()),
            "ALTER EXTENSION owner_probe DROP TEXT SEARCH CONFIGURATION dst.cfg;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert!(detached.extension_membership(&member).is_none());
        assert_eq!(detached.text_search_configuration(&new).unwrap().id(), id);

        let removed = apply(child(moved), "DROP EXTENSION owner_probe RESTRICT;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.text_search_configuration(&new).is_none());
        assert!(member.catalog_name(&removed).is_none());
        assert_eq!(
            removed.text_search_configuration(&old).unwrap().id(),
            replacement
        );
        assert!(removed.extension_membership(&member).is_none());
        let retired_history = removed.extension_membership_history(&member);
        assert_eq!(retired_history.len(), 2);
        assert!(retired_history[0].is_add());
        assert!(!retired_history[1].is_add());
        let (deleted, source) = removed
            .inner
            .catalog
            .text_search_configurations
            .deleted(&new)
            .unwrap();
        assert_eq!(deleted.id(), id);
        let d = FullName::with_schema("public", "d");
        let e = FullName::with_schema("public", "e");
        assert!(deleted.mappings().lookup("word").eq([&e, &d]));
        assert!(original.mappings().lookup("word").eq([&d, &e]));
        assert!(source.is_some());

        assert_eq!(member.catalog_name(&parent), Some(old));
        assert_eq!(parent.extension_membership(&member), Some("owner_probe"));
        Ok(())
    }
}
