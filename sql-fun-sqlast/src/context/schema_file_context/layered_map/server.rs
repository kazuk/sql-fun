use crate::context::schema_file_context::layered_map::{Definition, LayeredCatalogMap};
use crate::{context::NamedCatalogKind, names::FullName};
use crate::{
    context::{ForeignServerBinding, ForeignServerId, FrozenBaseContext},
    sem::{ForeignServerDefinition, SourcePathWithSpan},
};

impl Definition<String> for ForeignServerBinding {
    type Id = ForeignServerId;
    type Deletion = Option<SourcePathWithSpan>;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.servers()?.0.get(key)
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        Some(base.servers()?.0.by_id(id)?.0)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.servers()?.0.deleted(key)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ServerCatalog(LayeredCatalogMap<String, ForeignServerBinding>);
impl ServerCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn insert(&mut self, definition: &ForeignServerDefinition) -> ForeignServerId {
        let binding = ForeignServerBinding::new(definition);
        let id = binding.id();
        self.0.insert(&definition.name().to_owned(), binding);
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
        if let Some((key, entry)) = self.0.by_id(id) {
            self.0.remove(&key.clone(), entry.clone(), source.cloned());
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ForeignServerInfoRead, ParseContext, ServerCatalog},
        test_helpers::{
            ownership::{apply_located_ownership_sql, ownership_context},
            schema_creation::child,
            statements::schema_postgres,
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
