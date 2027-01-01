use crate::{catalog_objects::LargeObject, context::CatalogLayerAccess};
/// Read large-object bindings in the current catalog layer.
pub trait LargeObjectInfoRead {
    #[doc(hidden)]
    fn large_object_binding(&self, access: CatalogLayerAccess, key: &u32) -> Option<&LargeObject>;

    #[doc(hidden)]
    fn large_object_key(&self, access: CatalogLayerAccess, id: u32) -> Option<&u32>;
}
