#[cfg(test)]
use crate::context::MappingCatalog;
use crate::{
    catalog_objects::UserMapping,
    context::{DeletedCatalogBinding, FrozenCatalogAccess},
};
/// Read bindings for foreign-server user mappings.
pub trait UserMappingInfoRead {
    #[cfg(test)]
    #[doc(hidden)]
    fn test_mappings(&self, access: FrozenCatalogAccess) -> Option<&MappingCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_user_mapping_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&UserMapping>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_user_mapping_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, UserMapping>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_user_mapping_key(&self, access: FrozenCatalogAccess, id: u64) -> Option<&String>;
}
