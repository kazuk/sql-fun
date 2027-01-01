use crate::{
    catalog_objects::ForeignDataWrapper,
    context::{
        DeletedCatalogBinding, ForeignDataWrapperId, ForeignDataWrapperInfoRead, FrozenBaseContext,
        FrozenCatalogAccess,
        schema_file_context::layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap},
    },
    sem::SourcePathWithSpan,
};
#[cfg(not(test))]
use crate::{context::NamedCatalogKind, names::FullName};

#[derive(Clone, Debug)]
pub struct ForeignDataWrapperBinding {
    id: ForeignDataWrapperId,
    definition: ForeignDataWrapper,
}

impl Definition<String> for ForeignDataWrapperBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        ForeignDataWrapperInfoRead::frozen_wrapper_binding(base, FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        ForeignDataWrapperInfoRead::frozen_deleted_wrapper_binding(
            base,
            FrozenCatalogAccess(()),
            key,
        )
    }
}

impl IdentifiedDefinition<String> for ForeignDataWrapperBinding {
    type Id = ForeignDataWrapperId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        ForeignDataWrapperInfoRead::frozen_wrapper_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WrapperCatalog(LayeredCatalogMap<String, ForeignDataWrapperBinding>);
impl WrapperCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn insert(&mut self, definition: ForeignDataWrapper) -> ForeignDataWrapperId {
        let id = ForeignDataWrapperId::allocate();
        self.0.insert(
            &definition.name().to_owned(),
            ForeignDataWrapperBinding { id, definition },
        );
        id
    }
    pub(crate) fn get(&self, name: &str) -> Option<&ForeignDataWrapper> {
        Some(&self.0.get(&name.to_owned())?.definition)
    }
    pub(crate) fn id(&self, name: &str) -> Option<ForeignDataWrapperId> {
        Some(self.0.get(&name.to_owned())?.id)
    }
    pub(crate) fn by_id(&self, id: ForeignDataWrapperId) -> Option<&ForeignDataWrapper> {
        Some(&self.0.by_id(id)?.1.definition)
    }
    #[cfg(not(test))]
    pub(in crate::context) fn list(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(entry) = slot.live() {
                visit(
                    NamedCatalogKind::ForeignDataWrapper,
                    &FullName::from_local_name(entry.definition.name()),
                );
            }
        }
    }
    pub(in crate::context) fn remove(
        &mut self,
        id: ForeignDataWrapperId,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.0.remove_by_id(id, source.cloned());
    }
}

#[cfg(test)]
mod test_wrapper_catalog {
    use crate::{
        context::{
            ForeignDataWrapperInfoRead, ForeignServerInfoRead, ParseContext, WrapperCatalog,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        sem::{OwnershipIdentity, TypeReference},
        test_helpers,
        test_helpers::{
            apply_located_ownership_sql, postgres, schema_creation_child as child, schema_postgres,
        },
    };

    #[test]
    fn local_replacement_masks_inherited_identity() -> testresult::TestResult {
        let parent = postgres("CREATE FOREIGN DATA WRAPPER w")?.freeze();
        let mut layer = WrapperCatalog::new(&parent);
        let original = layer.id("w").unwrap();
        let local = layer.insert(parent.foreign_data_wrapper("w").unwrap().clone());
        assert_ne!(original, local);
        assert!(layer.by_id(original).is_none());
        layer.remove(local, None);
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
        let mut base = test_helpers::catalog();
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
        let identity = OwnershipIdentity::foreign_data_wrapper(old);
        assert_eq!(
            identity.display(&original).as_deref(),
            Some("foreign data wrapper w")
        );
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
        if statement.starts_with("DROP FUNCTION") {
            let wrapper = next.foreign_data_wrapper("w").unwrap();
            assert_eq!(
                wrapper.validator(),
                Some(&["public".into(), "v".into()][..])
            );
            assert_eq!(next.foreign_data_wrapper_id("w"), Some(old));
            assert!(next.foreign_server("old_server").is_some());
            if let Some(parent) = parent {
                assert_eq!(parent.foreign_data_wrapper_id("w"), Some(old));
            }
            return Ok(());
        }
        let key = "w".to_owned();
        let (entry, source) = next
            .catalog()
            .foreign_data_wrappers
            .0
            .deleted(&key)
            .unwrap();
        assert_eq!(entry.id, old);
        assert!(entry.definition.validator().is_some());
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
        assert!(identity.name(&recreated).is_none());
        assert!(identity.display(&recreated).is_none());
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
        if let Some(parent) = parent {
            assert_eq!(parent.foreign_data_wrapper_id("w"), Some(old));
            assert!(parent.foreign_server("old_server").is_some());
        }
        Ok(())
    }
}

impl WrapperCatalog {
    pub(crate) fn frozen_wrapper_binding(
        &self,
        key: &String,
    ) -> Option<&ForeignDataWrapperBinding> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_wrapper_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignDataWrapperBinding>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_wrapper_key(&self, id: ForeignDataWrapperId) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
