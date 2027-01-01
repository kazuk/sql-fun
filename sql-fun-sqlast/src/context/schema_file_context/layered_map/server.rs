use crate::{
    catalog_objects::ForeignServer,
    context::{
        DeletedCatalogBinding, ForeignServerBinding, ForeignServerId, ForeignServerInfoRead,
        FrozenBaseContext, FrozenCatalogAccess, NamedCatalogKind,
        schema_file_context::layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap},
    },
    names::FullName,
    sem::SourcePathWithSpan,
};

impl Definition<String> for ForeignServerBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        ForeignServerInfoRead::frozen_server_binding(base, FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        ForeignServerInfoRead::frozen_deleted_server_binding(base, FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<String> for ForeignServerBinding {
    type Id = ForeignServerId;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        ForeignServerInfoRead::frozen_server_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ServerCatalog(LayeredCatalogMap<String, ForeignServerBinding>);
impl ServerCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn insert(&mut self, definition: ForeignServer) -> ForeignServerId {
        let binding = ForeignServerBinding::new(definition);
        let id = binding.id();
        self.0.insert(&binding.name().to_owned(), binding);
        id
    }
    pub(crate) fn get(&self, name: &str) -> Option<&ForeignServerBinding> {
        self.0.get(&name.to_owned())
    }
    pub(crate) fn by_id(&self, id: ForeignServerId) -> Option<&ForeignServerBinding> {
        Some(self.0.by_id(id)?.1)
    }
    pub(in crate::context) fn list(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(entry) = slot.live() {
                visit(
                    NamedCatalogKind::ForeignServer,
                    &FullName::from_local_name(entry.name()),
                );
            }
        }
    }
    pub(in crate::context) fn remove(
        &mut self,
        id: ForeignServerId,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.0.remove_by_id(id, source.cloned());
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ForeignServerInfoRead, ParseContext, ServerCatalog},
        test_helpers::{
            apply_located_ownership_sql, ownership_context, schema_creation_child as child,
            schema_postgres,
        },
    };

    #[test]
    fn inherited_deletion_retains_server_and_drop_location() -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE EXTENSION servers;
             CREATE FOREIGN DATA WRAPPER w;
             CREATE SERVER s FOREIGN DATA WRAPPER w;
             ALTER EXTENSION servers ADD SERVER s;",
            ownership_context(),
        )?
        .freeze();
        let original = parent.foreign_server("s").unwrap();
        let drop = "DROP EXTENSION servers CASCADE";
        let removed =
            apply_located_ownership_sql(child(parent.clone()), &format!("-- drop\n{drop};"), drop)?
                .freeze();
        let layer = ServerCatalog::new(&removed);
        let (definition, source) = layer.0.deleted(&"s".to_owned()).unwrap();
        assert_eq!(definition, original);
        assert_eq!(source.as_ref().unwrap().span().offset(), "-- drop\n".len());
        assert!(layer.by_id(original.id()).is_none());
        assert_eq!(parent.foreign_server_by_id(original.id()), Some(original));
        Ok(())
    }
}

impl ServerCatalog {
    pub(crate) fn frozen_server_binding(&self, key: &String) -> Option<&ForeignServerBinding> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_server_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignServerBinding>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_server_key(&self, id: ForeignServerId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
