use crate::sem::{ForeignServerDefinition, UserMappingIdentity};

/// Database-wide foreign server lookup.
pub trait ForeignServerInfoRead {
    /// Whether this server/principal pair has a visible mapping.
    fn has_user_mapping(&self, _key: &UserMappingIdentity) -> bool {
        false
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
