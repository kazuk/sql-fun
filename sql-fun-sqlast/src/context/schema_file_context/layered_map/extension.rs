//! Keep installation overrides and storage identity private to extension lookup.
use crate::{
    catalog_objects::Extension,
    context::{
        DeletedCatalogBinding, ExtensionDefinition, ExtensionId, ExtensionInfoRead,
        FrozenBaseContext, FrozenCatalogAccess, NamedCatalogKind,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, Slot,
        },
    },
    names::FullName,
    sem::SourcePathWithSpan,
};
#[derive(Debug, Clone)]
pub struct ExtensionBinding {
    id: ExtensionId,
    declaration: Option<Extension>,
    schema: Option<String>,
}

impl Definition<String> for ExtensionBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        ExtensionInfoRead::frozen_extension_binding(base, FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        ExtensionInfoRead::frozen_deleted_extension_binding(base, FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<String> for ExtensionBinding {
    type Id = ExtensionId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        ExtensionInfoRead::frozen_extension_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Debug, Default, Clone)]
pub struct ExtensionCatalog(LayeredCatalogMap<String, ExtensionBinding>);

impl ExtensionCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(in crate::context) fn get(&self, name: &str) -> Option<ExtensionDefinition<'_>> {
        let binding = self.0.get(&name.to_owned())?;
        Some(ExtensionDefinition::new(
            binding.id,
            binding.declaration.as_ref(),
            binding.schema.as_deref(),
        ))
    }
    pub(in crate::context) fn get_by_id(&self, id: ExtensionId) -> Option<ExtensionDefinition<'_>> {
        let (_, binding) = self.0.by_id(id)?;
        Some(ExtensionDefinition::new(
            binding.id,
            binding.declaration.as_ref(),
            binding.schema.as_deref(),
        ))
    }

    pub(in crate::context) fn name_by_id(&self, id: ExtensionId) -> Option<&str> {
        self.0.by_id(id).map(|(name, _)| name.as_str())
    }

    pub(in crate::context) fn create(
        &mut self,
        name: &str,
        schema: Option<&str>,
        declaration: Extension,
    ) -> ExtensionId {
        let id = ExtensionId::allocate();
        self.0.insert(
            &name.to_owned(),
            ExtensionBinding {
                id,
                schema: schema.map(str::to_owned),
                declaration: Some(declaration),
            },
        );
        id
    }
    pub(in crate::context) fn install(&mut self, name: &str, schema: Option<&str>) -> ExtensionId {
        let key = name.to_owned();
        let id = self
            .0
            .get(&key)
            .map_or_else(ExtensionId::allocate, IdentifiedDefinition::identity);
        // Only a live declaration in this script's layer belongs to this installation.
        let declaration = match self.0.slots.get(name) {
            Some(Slot::Live(binding)) => binding.declaration.clone(),
            _ => None,
        };
        self.0.insert(
            &key,
            ExtensionBinding {
                id,
                declaration,
                schema: schema.map(str::to_owned),
            },
        );
        id
    }
    pub(in crate::context) fn remove_id(
        &mut self,
        id: ExtensionId,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.0.remove_by_id(id, source.cloned());
    }
    pub(in crate::context) fn list(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (name, slot) in self.0.slots.iter() {
            if slot.live().is_some() {
                visit(
                    NamedCatalogKind::Extension,
                    &FullName::from_local_name(&name),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        StringSpan,
        context::{
            MutSourcePathWithSpan, ParseContext,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        sem::SourcePathWithSpan,
        test_helpers,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    #[test]
    fn installation_preserves_identity_and_only_live_local_declarations() -> testresult::TestResult
    {
        let name = "bundle".to_owned();
        let mut layer = postgres("CREATE EXTENSION bundle WITH SCHEMA public")?;
        let id = layer.catalog().extensions.0.get(&name).unwrap().id;
        layer.enter_extension_script(&name, None);
        let catalog = &layer.catalog().extensions;
        let binding = catalog.0.by_id(id).unwrap().1;
        assert!(binding.schema.is_none());
        assert!(binding.declaration.is_some());
        let mut count = 0;
        catalog.list(&mut |_, _| count += 1);
        assert_eq!(count, 1);
        let parent = layer.freeze();
        let mut script = child(parent.clone());
        script.enter_extension_script(&name, Some("public"));
        let installed = script.freeze();
        let binding = installed.extensions().unwrap().0.by_id(id).unwrap().1;
        assert!(binding.declaration.is_none());
        assert_eq!(binding.schema.as_deref(), Some("public"));
        let previous = parent.extensions().unwrap().0.by_id(id).unwrap().1;
        assert!(previous.declaration.is_some());
        assert!(previous.schema.is_none());
        Ok(())
    }

    #[test]
    fn script_after_local_drop_starts_without_a_declaration() -> testresult::TestResult {
        let name = "bundle".to_owned();
        let layer = postgres("CREATE EXTENSION bundle")?;
        let old_id = layer.catalog().extensions.0.get(&name).unwrap().id;
        let mut layer = apply(layer, "DROP EXTENSION bundle")?;
        layer.enter_extension_script(&name, None);
        let map = &layer.catalog().extensions.0;
        let new_id = map.get(&name).unwrap().id;
        assert_ne!(new_id, old_id);
        assert!(map.by_id(old_id).is_none());
        let (key, binding) = map.by_id(new_id).unwrap();
        assert_eq!(key, &name);
        assert_eq!(binding.id, new_id);
        assert!(binding.declaration.is_none());
        assert!(binding.schema.is_none());
        Ok(())
    }

    #[rstest::rstest]
    #[case::explicit("DROP EXTENSION bundle")]
    #[case::cascade("DROP SCHEMA owned CASCADE")]
    fn frozen_removal_retains_source_and_retires_identity(
        #[case] sql: &str,
    ) -> testresult::TestResult {
        let name = "bundle".to_owned();
        let parent =
            postgres("CREATE SCHEMA owned; CREATE EXTENSION bundle WITH SCHEMA owned")?.freeze();
        let id = parent.extensions().unwrap().0.get(&name).unwrap().id;
        let source = SourcePathWithSpan::new("remove.sql", &StringSpan::new(23, sql.len()));
        let mut layer = child(parent.clone());
        layer.set_source_path_with_span(&source);
        let dropped = apply(layer, sql)?.freeze();
        let next = child(dropped.clone());
        let map = &next.catalog().extensions.0;
        assert!(map.by_id(id).is_none());
        assert!(map.get(&name).is_none());
        let (deleted, location) = map.deleted(&name).unwrap();
        assert_eq!(deleted.id, id);
        assert!(deleted.declaration.is_some());
        assert_eq!(deleted.schema.as_deref(), Some("owned"));
        let location = location.as_ref().unwrap();
        assert_eq!(location.source_path(), source.source_path());
        assert_eq!(location.span(), source.span());
        let recreated = apply(next, "CREATE EXTENSION bundle WITH SCHEMA public")?.freeze();
        let current = &recreated.extensions().unwrap().0;
        assert_ne!(current.get(&name).unwrap().id, id);
        assert!(current.by_id(id).is_none());
        assert!(current.deleted(&name).is_none());
        assert!(dropped.extensions().unwrap().0.get(&name).is_none());
        let original = parent.extensions().unwrap().0.by_id(id).unwrap().1;
        assert_eq!(original.schema.as_deref(), Some("owned"));
        Ok(())
    }

    #[rstest::rstest]
    #[case::duplicate("CREATE EXTENSION bundle WITH SCHEMA public", 1)]
    #[case::conditional("CREATE EXTENSION IF NOT EXISTS bundle WITH SCHEMA public", 0)]
    fn duplicate_create_preserves_installed_binding_and_dependencies(
        #[case] sql: &str,
        #[case] problems: usize,
    ) -> testresult::TestResult {
        let name = "bundle".to_owned();
        let mut layer = postgres("CREATE SCHEMA other; CREATE EXTENSION bundle")?;
        layer.enter_extension_script(&name, Some("other"));
        layer.register_extension_requirements(&name, &[])?;
        let target = test_helpers::extension_identity(&layer, &name);
        let before = layer.catalog().dependency_targets(&target).to_vec();
        assert_eq!(before, [DependencyIdentity::Schema("other".to_owned())]);
        let id = layer.catalog().extensions.0.get(&name).unwrap().id;
        let layer = apply(layer, sql)?;
        assert_eq!(layer.problems().len(), problems);
        let binding = layer.catalog().extensions.0.by_id(id).unwrap().1;
        assert!(binding.declaration.is_some());
        assert_eq!(binding.schema.as_deref(), Some("other"));
        assert_eq!(layer.catalog().dependency_targets(&target), before);
        Ok(())
    }
}

impl ExtensionCatalog {
    pub(crate) fn frozen_extension_binding(&self, key: &String) -> Option<&ExtensionBinding> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_extension_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ExtensionBinding>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_extension_key(&self, id: ExtensionId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
