use crate::{
    catalog_objects::ForeignDataWrapper,
    context::{DeletedCatalogBinding, ForeignDataWrapperBinding, FrozenCatalogAccess},
    sem::{
        AnalysisError, CreateForeignDataWrapper, DropForeignDataWrapper, OwnedObjectDefinition,
        OwnerSpecification, OwnershipIdentity,
    },
};

/// Identity of one wrapper creation across catalog layers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ForeignDataWrapperId(u64);
impl ForeignDataWrapperId {
    pub(crate) fn ownership(&self) -> OwnedObjectDefinition {
        OwnedObjectDefinition::new(
            &OwnershipIdentity::foreign_data_wrapper(*self),
            Some(&OwnerSpecification::current_user()),
        )
    }
    pub(super) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("wrapper identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Read analyzed foreign-data wrappers by their database-wide identifier.
pub trait ForeignDataWrapperInfoRead {
    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_wrapper_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ForeignDataWrapperBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_wrapper_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignDataWrapperBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_wrapper_key(
        &self,
        access: FrozenCatalogAccess,
        id: ForeignDataWrapperId,
    ) -> Option<&String>;

    /// Resolve the effective binding for dependency registration.
    fn foreign_data_wrapper_id(&self, _name: &str) -> Option<ForeignDataWrapperId>;
    /// Resolve a live dependency for diagnostics and description.
    fn foreign_data_wrapper_by_id(&self, _id: ForeignDataWrapperId) -> Option<&ForeignDataWrapper>;
    /// Look up a visible wrapper. Builtin-only catalogs contain no wrappers.
    fn foreign_data_wrapper(&self, _name: &str) -> Option<&ForeignDataWrapper>;
}

/// Register analyzed wrappers in the current catalog layer.
pub trait ForeignDataWrapperInfoWrite: Sized {
    /// Apply the resolved PostgreSQL wrapper removal plan.
    fn apply_drop_foreign_data_wrapper(
        self,
        statement: &DropForeignDataWrapper,
    ) -> Result<Self, AnalysisError>;
    /// Store a validated wrapper definition in this layer.
    fn register_foreign_data_wrapper(self, definition: &CreateForeignDataWrapper) -> Self;
}
