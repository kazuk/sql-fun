use crate::{
    catalog_objects::ForeignServer,
    context::{DeletedCatalogBinding, FrozenCatalogAccess},
    sem::{
        ForeignServerDefinition, OwnedObjectDefinition, OwnerSpecification, OwnershipIdentity,
        UserMappingIdentity,
    },
};

/// Stable identity of a single foreign server creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ForeignServerId(u64);
impl ForeignServerId {
    pub(crate) fn ownership(self) -> OwnedObjectDefinition {
        OwnedObjectDefinition::new(
            &OwnershipIdentity::foreign_server(self),
            Some(&OwnerSpecification::current_user()),
        )
    }
    pub(super) const fn raw(self) -> u64 {
        self.0
    }
    fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("server identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// A registered server and the wrapper binding resolved by its declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignServerBinding {
    id: ForeignServerId,
    definition: ForeignServer,
}

impl ForeignServerBinding {
    pub(super) fn new(definition: ForeignServer) -> Self {
        Self {
            id: ForeignServerId::allocate(),
            definition,
        }
    }
    /// Identity of this creation.
    pub const fn id(&self) -> ForeignServerId {
        self.id
    }
    /// Installed server with its original wrapper binding.
    pub const fn definition(&self) -> &ForeignServer {
        &self.definition
    }
    /// Database-wide server name.
    pub fn name(&self) -> &str {
        self.definition.name()
    }
}

/// Database-wide foreign server lookup.
pub trait ForeignServerInfoRead {
    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_server_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ForeignServerBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_server_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignServerBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_server_key(
        &self,
        access: FrozenCatalogAccess,
        id: ForeignServerId,
    ) -> Option<&String>;

    /// Whether this server/principal pair has a visible mapping.
    fn has_user_mapping(&self, _key: &UserMappingIdentity) -> bool;
    /// Resolve a live server creation, excluding masked or replaced definitions.
    fn foreign_server_by_id(&self, _id: ForeignServerId) -> Option<&ForeignServerBinding>;
    /// Look up a server by its logical identifier.
    fn foreign_server(&self, _name: &str) -> Option<&ForeignServerBinding>;
}

/// Register a foreign server after successful analysis.
pub trait ForeignServerInfoWrite: Sized {
    /// Publish a resolved mapping and register its server dependency.
    fn register_user_mapping(&mut self, key: &UserMappingIdentity);
    /// Remove a mapping and its dependency.
    fn remove_user_mapping(&mut self, key: &UserMappingIdentity);
    /// Register the completed catalog definition.
    fn register_foreign_server(&mut self, definition: &ForeignServerDefinition);
}
