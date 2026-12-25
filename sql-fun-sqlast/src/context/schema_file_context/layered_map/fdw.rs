use crate::context::schema_file_context::layered_map::{Definition, LayeredCatalogMap};
use crate::context::{NamedCatalogKind, NamedObject, NamedObjectQuery};
use crate::names::FullName;
use crate::{
    context::{ForeignDataWrapperId, FrozenBaseContext},
    sem::{CreateForeignDataWrapper, SourcePathWithSpan},
};

#[derive(Clone, Debug)]
struct Entry {
    id: ForeignDataWrapperId,
    definition: CreateForeignDataWrapper,
}

impl Definition<String> for Entry {
    type Id = ForeignDataWrapperId;
    type Deletion = Option<SourcePathWithSpan>;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.wrappers()?.0.get(key)
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        Some(base.wrappers()?.0.by_id(id)?.0)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.wrappers()?.0.deleted(key)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WrapperCatalog(LayeredCatalogMap<String, Entry>);
impl WrapperCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn insert(&mut self, definition: &CreateForeignDataWrapper) -> ForeignDataWrapperId {
        let id = ForeignDataWrapperId::allocate();
        self.0.insert(
            &definition.name().to_owned(),
            Entry {
                id,
                definition: definition.clone(),
            },
        );
        id
    }
    pub(crate) fn get(&self, name: &str) -> Option<&CreateForeignDataWrapper> {
        Some(&self.0.get(&name.to_owned())?.definition)
    }
    pub(crate) fn id(&self, name: &str) -> Option<ForeignDataWrapperId> {
        Some(self.0.get(&name.to_owned())?.id)
    }
    pub(crate) fn by_id(&self, id: ForeignDataWrapperId) -> Option<&CreateForeignDataWrapper> {
        Some(&self.0.by_id(id)?.1.definition)
    }
    pub(in crate::context) fn list<'a>(
        &'a self,
        query: &NamedObjectQuery<'_>,
        results: &mut Vec<NamedObject<'a>>,
    ) {
        if !query.includes_wrappers() {
            return;
        }
        for (_, slot) in self.0.slots.iter() {
            if let Some(entry) = slot.live() {
                query.select(
                    results,
                    NamedCatalogKind::ForeignDataWrapper,
                    &FullName::from_local_name(entry.definition.name()),
                );
            }
        }
    }
    pub(in crate::context) fn masks(&self, name: &str) -> bool {
        self.0.masks_local_key(name)
    }
    pub(in crate::context) fn remove(
        &mut self,
        id: ForeignDataWrapperId,
        source: Option<&SourcePathWithSpan>,
    ) {
        if let Some((key, entry)) = self.0.by_id(id) {
            self.0.remove(&key.clone(), entry.clone(), source.cloned());
        }
    }
}

#[cfg(test)]
mod test_wrapper_catalog {
    use crate::context::WrapperCatalog;
    use crate::test_helpers::schema_creation::postgres;
    use crate::{
        context::{
            BaseParseContext, ForeignDataWrapperInfoRead, ForeignServerInfoRead, ListingKind,
            NamedObjectQuery, ParseContext, dependency::DependencyIdentity,
        },
        sem::TypeReference,
        test_helpers::{
            ownership::apply_located_ownership_sql, query, schema_creation::child,
            statements::schema_postgres,
        },
    };

    #[test]
    fn local_replacement_masks_inherited_identity() -> testresult::TestResult {
        let parent = postgres("CREATE FOREIGN DATA WRAPPER w")?.freeze();
        let mut layer = WrapperCatalog::new(&parent);
        let original = layer.id("w").unwrap();
        let local = layer.insert(parent.foreign_data_wrapper("w").unwrap());
        assert_ne!(original, local);
        assert!(layer.by_id(original).is_none());
        layer.remove(local, None);
        assert!(layer.masks("w"));
        assert!(layer.get("w").is_none());
        assert_eq!(layer.0.deleted(&"w".to_owned()).unwrap().0.id, local);
        assert_eq!(parent.foreign_data_wrapper_id("w"), Some(original));
        Ok(())
    }

    #[rstest::rstest]
    #[case::validator("DROP FUNCTION public.v(text[], oid) CASCADE", "")]
    #[case::extension(
        "DROP EXTENSION wrappers CASCADE",
        "CREATE EXTENSION wrappers; ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER w;"
    )]
    fn cascade_retains_source_and_recreation_is_independent(
        #[case] statement: &str,
        #[case] membership: &str,
        #[values(false, true)] inherited: bool,
    ) -> testresult::TestResult {
        let mut base = query::catalog();
        base.setup_type(TypeReference::from_master_type_name("oid"));
        let original = schema_postgres(
            &format!(
                "CREATE FUNCTION public.v(text[], oid) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
            CREATE FOREIGN DATA WRAPPER w VALIDATOR public.v;
            CREATE SERVER old_server FOREIGN DATA WRAPPER w; {membership}"
            ),
            child(base.freeze()),
        )?;
        let old = original.foreign_data_wrapper_id("w").unwrap();
        let (parent, layer) = if inherited {
            let parent = original.freeze();
            let layer = child(parent.clone());
            (Some(parent), layer)
        } else {
            (None, original)
        };
        let removed =
            apply_located_ownership_sql(layer, &format!("-- drop\n{statement};"), statement)?
                .freeze();
        let next = child(removed);
        let key = "w".to_owned();
        let (entry, source) = next
            .catalog()
            .foreign_data_wrappers
            .0
            .deleted(&key)
            .unwrap();
        assert_eq!(entry.id, old);
        assert!(entry.definition.validator_identity().is_some());
        let location = source.as_ref().unwrap();
        assert_eq!(location.source_path(), std::path::Path::new("creation.sql"));
        assert_eq!(location.span().offset(), "-- drop\n".len());
        assert_eq!(location.span().len(), statement.len());
        assert!(next.foreign_server("old_server").is_none());
        let mut recreated = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER w; CREATE SERVER new_server FOREIGN DATA WRAPPER w;",
            next,
        )?;
        let new = recreated.foreign_data_wrapper_id("w").unwrap();
        assert_ne!(old, new);
        recreated
            .inner
            .catalog
            .foreign_data_wrappers
            .remove(old, None);
        assert!(recreated.foreign_data_wrapper_by_id(old).is_none());
        assert!(recreated.foreign_data_wrapper_by_id(new).is_some());
        assert!(
            recreated
                .catalog()
                .foreign_data_wrappers
                .0
                .deleted(&key)
                .is_none()
        );
        assert!(
            recreated
                .direct_dependents(&DependencyIdentity::foreign_data_wrapper(old))
                .is_empty()
        );
        assert_eq!(
            recreated
                .direct_dependents(&DependencyIdentity::foreign_data_wrapper(new))
                .len(),
            1
        );
        let query = NamedObjectQuery::new(
            Some(&[ListingKind::ForeignDataWrapper]),
            None,
            Some("w"),
            None,
        );
        assert_eq!(recreated.list_named_objects(&query).len(), 1);
        if let Some(parent) = parent {
            assert_eq!(parent.foreign_data_wrapper_id("w"), Some(old));
            assert!(parent.foreign_server("old_server").is_some());
        }
        Ok(())
    }
}
