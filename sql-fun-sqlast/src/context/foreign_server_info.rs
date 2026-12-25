use crate::sem::{ForeignServerDefinition, UserMappingIdentity};

/// Stable identity of a single foreign server creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ForeignServerId(u64);
impl ForeignServerId {
    pub(crate) fn allocate() -> Self {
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

/// Database-wide foreign server lookup.
pub trait ForeignServerInfoRead {
    /// Whether this server/principal pair has a visible mapping.
    fn has_user_mapping(&self, _key: &UserMappingIdentity) -> bool {
        false
    }
    /// Resolve a live server creation, excluding masked or replaced definitions.
    fn foreign_server_by_id(&self, _id: ForeignServerId) -> Option<&ForeignServerDefinition> {
        None
    }
    /// Look up a server by its logical identifier.
    fn foreign_server(&self, _name: &str) -> Option<&ForeignServerDefinition> {
        None
    }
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
