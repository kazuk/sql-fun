#[cfg(test)]
use crate::context::TransformCatalog;
use crate::{
    catalog_objects::Transform,
    context::{DeletedCatalogBinding, FrozenCatalogAccess, TransformBinding, TransformId},
    sem::{TransformDefinition, TransformIdentity},
};

/// Read PostgreSQL transforms by canonical data type and language.
pub trait TransformationInfoRead {
    #[cfg(test)]
    #[doc(hidden)]
    fn test_transforms(&self, access: FrozenCatalogAccess) -> Option<&TransformCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_transform_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&TransformBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_transform_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TransformBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_transform_key(&self, access: FrozenCatalogAccess, id: TransformId)
    -> Option<&String>;

    /// Look up an installed transform in the effective catalog.
    fn transformation(&self, _identity: &TransformIdentity) -> Option<&Transform>;
}

/// Register PostgreSQL transforms in a writable catalog layer.
pub trait TransformationInfoWrite: Sized {
    /// Publish a validated transform and its dependencies.
    fn register_transformation(self, definition: &TransformDefinition) -> Self;
}
