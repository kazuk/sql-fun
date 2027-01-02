use crate::{catalog_objects::UserMapping, context::CatalogLayerAccess};
/// Read bindings for foreign-server user mappings.
pub trait UserMappingInfoRead {
    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn user_mapping_binding(
        &self,
        access: CatalogLayerAccess,
        key: &String,
    ) -> Option<&UserMapping>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn user_mapping_key(&self, access: CatalogLayerAccess, id: u64) -> Option<&String>;
}
