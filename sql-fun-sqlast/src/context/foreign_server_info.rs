use crate::sem::ForeignServerDefinition;

/// Database-wide foreign server lookup.
pub trait ForeignServerInfoRead {
    /// Look up a server by its logical identifier.
    fn foreign_server(&self, _name: &str) -> Option<&ForeignServerDefinition> {
        None
    }
}

/// Register a foreign server after successful analysis.
pub trait ForeignServerInfoWrite: Sized {
    /// Register the completed catalog definition.
    fn register_foreign_server(&mut self, definition: &ForeignServerDefinition);
}
