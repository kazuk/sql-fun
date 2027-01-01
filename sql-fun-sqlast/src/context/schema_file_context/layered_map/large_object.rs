//! Restrict local writes to appending privileges without changing the bound OID.
use crate::{
    catalog_objects::LargeObject,
    context::{
        CatalogLayerAccess, FrozenBaseContext, LargeObjectInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, Slot,
        },
    },
    sem::ObjectPrivilegeDeclaration,
};

impl Definition<u32> for LargeObject {
    type Deletion = ();

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &u32) -> Option<&'a Self> {
        base.large_object_binding(CatalogLayerAccess(()), key)
    }
}

impl IdentifiedDefinition<u32> for LargeObject {
    type Id = u32;
    fn identity(&self) -> u32 {
        self.oid()
    }
    fn inherited_key(base: &FrozenBaseContext, id: u32) -> Option<&u32> {
        base.large_object_key(CatalogLayerAccess(()), id)
    }
}

#[derive(Clone, Debug)]
pub struct LargeObjectCatalog(LayeredCatalogMap<u32, LargeObject>);

impl LargeObjectCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(in crate::context) fn declarations(&self, oid: u32) -> &[ObjectPrivilegeDeclaration] {
        self.0
            .get(&oid)
            .map_or(&[], LargeObject::privilege_declarations)
    }

    pub(in crate::context) fn append(&mut self, update: &LargeObject) {
        let oid = update.oid();
        if let Some(Slot::Live(local)) = self.0.slots.get_mut(&oid.to_string()) {
            local.append_privileges(update);
            return;
        }

        let record = if let Some(inherited) = self.0.get(&oid) {
            let mut record = inherited.clone();
            record.append_privileges(update);
            record
        } else {
            update.clone()
        };
        self.0.insert(&oid, record);
    }
}

#[cfg(test)]
mod test_large_object_catalog {
    use crate::context::{CatalogLayerAccess, LargeObjectInfoRead};

    use crate::{
        context::{OwnershipInfoRead, ParseContext},
        sem::PrivilegeOperation,
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer},
    };
    use std::path::Path;

    #[test]
    fn appends_preserve_order_and_oid_bindings_across_layers() -> testresult::TestResult {
        let parent = apply_ownership_sql(
            ownership_context(),
            "GRANT SELECT ON LARGE OBJECT 7, 8 TO alice",
        )?
        .into_context();
        let parent = apply_ownership_sql(parent, "REVOKE SELECT ON LARGE OBJECT 7 FROM alice")?
            .into_context()
            .freeze();
        let child = schema_layer(Path::new("child.sql"), &parent);
        let child = apply_ownership_sql(
            child,
            "GRANT SELECT ON LARGE OBJECT 7 TO alice WITH GRANT OPTION",
        )?
        .into_context();
        let child = apply_ownership_sql(
            child,
            "REVOKE GRANT OPTION FOR SELECT ON LARGE OBJECT 7 FROM alice CASCADE",
        )?
        .into_context()
        .freeze();
        let grandchild = schema_layer(Path::new("grandchild.sql"), &child).freeze();

        let history = child.large_object_privilege_declarations(7);
        assert_eq!(history.len(), 4);
        assert_eq!(*history[0].operation(), PrivilegeOperation::Grant(false));
        assert_eq!(
            *history[1].operation(),
            PrivilegeOperation::Revoke(false, false)
        );
        assert_eq!(*history[2].operation(), PrivilegeOperation::Grant(true));
        assert_eq!(
            *history[3].operation(),
            PrivilegeOperation::Revoke(true, true)
        );
        assert_eq!(parent.large_object_privilege_declarations(7), &history[..2]);
        assert_eq!(grandchild.large_object_privilege_declarations(7), history);

        for layer in [&parent, &child, &grandchild] {
            assert_eq!(layer.large_object_privilege_declarations(8), &history[..1]);
            assert!(layer.large_object_privilege_declarations(9).is_empty());
            assert!(
                layer
                    .large_object_binding(CatalogLayerAccess(()), &9)
                    .is_none()
            );
            assert!(layer.large_object_key(CatalogLayerAccess(()), 9).is_none());
            for oid in [7, 8] {
                let key = layer
                    .large_object_key(CatalogLayerAccess(()), oid)
                    .expect("bound OID");
                let record = layer
                    .large_object_binding(CatalogLayerAccess(()), key)
                    .expect("live OID");
                assert_eq!(*key, oid);
                assert_eq!(record.oid(), oid);
                assert!(std::ptr::eq(
                    record,
                    layer
                        .large_object_binding(CatalogLayerAccess(()), &oid)
                        .expect("live OID"),
                ));
            }
        }
        Ok(())
    }
}

impl LargeObjectCatalog {
    pub(crate) fn large_object_binding(&self, key: &u32) -> Option<&LargeObject> {
        self.0.get(key)
    }

    pub(crate) fn large_object_key(&self, id: u32) -> Option<&u32> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
