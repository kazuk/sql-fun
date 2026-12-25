use crate::{
    names::FullName,
    sem::{CreateForeignDataWrapper, OwnedObjectDefinition, OwnerSpecification, OwnershipIdentity},
};

/// Identity of one wrapper creation across catalog layers.
#[derive(Clone, Debug, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForeignDataWrapperId {
    creation: u64,
    // Keep the original spelling available to context-free ownership diagnostics.
    name: Box<FullName>,
}
impl PartialEq for ForeignDataWrapperId {
    fn eq(&self, other: &Self) -> bool {
        self.creation == other.creation
    }
}
impl std::hash::Hash for ForeignDataWrapperId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.creation.hash(state);
    }
}
impl ForeignDataWrapperId {
    pub(crate) fn ownership(&self) -> OwnedObjectDefinition {
        OwnedObjectDefinition::new(
            &OwnershipIdentity::foreign_data_wrapper(self.clone()),
            Some(&OwnerSpecification::current_user()),
        )
    }
    pub(crate) const fn name(&self) -> &FullName {
        &self.name
    }
    pub(super) fn allocate(name: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("wrapper identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => {
                    return Self {
                        creation: previous,
                        name: Box::new(FullName::from_local_name(name)),
                    };
                }
                Err(observed) => current = observed,
            }
        }
    }
}

/// Read analyzed foreign-data wrappers by their database-wide identifier.
pub trait ForeignDataWrapperInfoRead {
    /// Resolve the effective binding for dependency registration.
    fn foreign_data_wrapper_id(&self, _name: &str) -> Option<ForeignDataWrapperId> {
        None
    }
    /// Resolve a live dependency for diagnostics and description.
    fn foreign_data_wrapper_by_id(
        &self,
        _id: ForeignDataWrapperId,
    ) -> Option<&CreateForeignDataWrapper> {
        None
    }
    /// Look up a visible wrapper. Builtin-only catalogs contain no wrappers.
    fn foreign_data_wrapper(&self, _name: &str) -> Option<&CreateForeignDataWrapper> {
        None
    }
}

/// Register analyzed wrappers in the current catalog layer.
pub trait ForeignDataWrapperInfoWrite: Sized {
    /// Store a validated wrapper definition in this layer.
    fn register_foreign_data_wrapper(self, definition: &CreateForeignDataWrapper) -> Self;
}
