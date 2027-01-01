use crate::{
    catalog_objects::AccessMethod,
    context::{DeletedCatalogBinding, FrozenCatalogAccess},
    sem::AccessMethodDefinition,
};

/// Reads from the effective database-wide access-method catalog.
pub trait AccessMethodInfoRead {
    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_access_method(
        &self,
        access: FrozenCatalogAccess,
        name: &String,
    ) -> Option<DeletedCatalogBinding<'_, AccessMethod>>;

    #[doc(hidden)]
    fn frozen_visit_local_access_methods(
        &self,
        access: FrozenCatalogAccess,
        visit: &mut dyn FnMut(&AccessMethod),
    );

    /// Authoritative exclusion capability, when supplied by the catalog source.
    fn access_method_can_exclude(&self, _name: &str) -> Option<bool>;

    /// Look up an access method by its normalized SQL identifier.
    fn access_method(&self, _name: &str) -> Option<&AccessMethod>;
}

/// Writes to a mutable schema layer.
pub trait AccessMethodInfoWrite: Sized {
    /// Publish a completed definition whose name was checked during analysis.
    fn register_access_method(self, definition: &AccessMethodDefinition) -> Self;
}
