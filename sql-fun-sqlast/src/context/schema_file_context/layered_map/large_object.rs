//! Restrict local writes to appending privileges without changing the bound OID.
use crate::{
    context::{
        FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, Slot,
        },
    },
    sem::ObjectPrivilegeDeclaration,
};

#[derive(Clone, Debug)]
struct LargeObjectDeclarations {
    oid: u32,
    privileges: Vec<ObjectPrivilegeDeclaration>,
}

impl Definition<u32> for LargeObjectDeclarations {
    type Deletion = ();

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &u32) -> Option<&'a Self> {
        base.large_objects()?.0.get(key)
    }
}

impl IdentifiedDefinition<u32> for LargeObjectDeclarations {
    type Id = u32;
    fn identity(&self) -> u32 {
        self.oid
    }
    fn inherited_key(base: &FrozenBaseContext, id: u32) -> Option<&u32> {
        Some(base.large_objects()?.0.by_id(id)?.0)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LargeObjectCatalog(LayeredCatalogMap<u32, LargeObjectDeclarations>);

impl LargeObjectCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(in crate::context) fn declarations(&self, oid: u32) -> &[ObjectPrivilegeDeclaration] {
        self.0
            .get(&oid)
            .map_or(&[], |record| record.privileges.as_slice())
    }

    pub(in crate::context) fn append(
        &mut self,
        oid: u32,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        if let Some(Slot::Live(local)) = self.0.slots.get_mut(&oid.to_string()) {
            local.privileges.push(declaration.clone());
            return;
        }
        let mut privileges = self.declarations(oid).to_vec();
        privileges.push(declaration.clone());
        self.0
            .insert(&oid, LargeObjectDeclarations { oid, privileges });
    }
}

#[cfg(test)]
mod test_large_object_catalog {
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
            let catalog = layer.large_objects().expect("schema catalog");
            assert_eq!(catalog.declarations(8), &history[..1]);
            assert!(catalog.declarations(9).is_empty());
            assert!(catalog.0.get(&9).is_none());
            assert!(catalog.0.by_id(9).is_none());
            for oid in [7, 8] {
                let (key, record) = catalog.0.by_id(oid).expect("bound OID");
                assert_eq!(*key, oid);
                assert_eq!(record.oid, oid);
                assert!(std::ptr::eq(record, catalog.0.get(&oid).expect("live OID")));
            }
        }
        Ok(())
    }
}
