use crate::{
    catalog_objects::Transform,
    context::{CatalogLayerAccess, TransformBinding, TransformId},
    sem::{TransformDefinition, TransformIdentity},
};

/// Read PostgreSQL transforms by canonical data type and language.
pub trait TransformationInfoRead {
    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn transform_binding(
        &self,
        access: CatalogLayerAccess,
        key: &String,
    ) -> Option<&TransformBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn transform_key(&self, access: CatalogLayerAccess, id: TransformId) -> Option<&String>;

    /// Look up an installed transform in the effective catalog.
    fn transformation(&self, _identity: &TransformIdentity) -> Option<&Transform>;
}

/// Register PostgreSQL transforms in a writable catalog layer.
pub trait TransformationInfoWrite: Sized {
    /// Publish a validated transform and its dependencies.
    fn register_transformation(self, definition: &TransformDefinition) -> Self;
}
