#[cfg(test)]
use crate::context::LargeObjectCatalog;
use crate::{catalog_objects::LargeObject, context::FrozenCatalogAccess};
/// Read large-object bindings in the current catalog layer.
pub trait LargeObjectInfoRead {
    #[cfg(test)]
    #[doc(hidden)]
    fn test_large_objects(&self, access: FrozenCatalogAccess) -> Option<&LargeObjectCatalog>;

    #[doc(hidden)]
    fn frozen_large_object_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &u32,
    ) -> Option<&LargeObject>;

    #[doc(hidden)]
    fn frozen_large_object_key(&self, access: FrozenCatalogAccess, id: u32) -> Option<&u32>;
}
