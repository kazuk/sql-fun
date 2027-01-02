use crate::{
    catalog_objects::CollationId,
    context::{CatalogLayerAccess, CollationBinding},
    error::AnalysisError,
    names::FullName,
    sem::{CollationDefinition, DropCollation},
};

/// Apply validated changes to this catalog component.
pub trait CollationInfoWrite: Sized {
    /// Install a validated PostgreSQL collation.
    fn install_collation(self, definition: &CollationDefinition) -> Self;
    /// Apply a preflighted DROP COLLATION.
    fn apply_drop_collation(self, drop: &DropCollation) -> Result<Self, AnalysisError>;
}

/// Read collation bindings.
pub trait CollationInfoRead {
    /// Resolve a built-in collation shared by SQLite and Turso.
    fn builtin_sqlite_collation(&self, name: &FullName) -> Option<FullName> {
        ["binary", "nocase", "rtrim"]
            .into_iter()
            .find(|builtin| name.name().as_str().eq_ignore_ascii_case(builtin))
            .map(FullName::from_local_name)
    }

    /// Resolve a user-registered SQLite collation.
    fn sqlite_registered_collation(&self, name: &FullName) -> Option<FullName>;

    /// Resolve the identity of a Turso locale collation.
    fn turso_locale_collation(&self, name: &FullName) -> Option<FullName>;

    /// Resolve an explicit SQLite COLLATE name from the loaded analysis metadata.
    /// This is separate from conflict-target catalog services. Registration is
    /// not implemented yet, so every name is currently absent, including builtins.
    /// No connection or ambient registry is inspected.
    fn resolve_sqlite_collation(&self, name: &FullName) -> Option<FullName>;

    #[doc(hidden)]
    fn collation_binding(
        &self,
        access: CatalogLayerAccess,
        key: &FullName,
    ) -> Option<&CollationBinding>;

    #[doc(hidden)]
    fn collation_key(&self, access: CatalogLayerAccess, id: CollationId) -> Option<&FullName>;
}
