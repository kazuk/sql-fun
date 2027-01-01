#[cfg(test)]
use crate::context::ExtensionCatalog;
use crate::{
    catalog_objects::Extension,
    context::{
        BaseParseContext, DeletedCatalogBinding, ExtensionBinding, FrozenCatalogAccess,
        NamedCatalogKind, SearchPathRead,
    },
    error::AnalysisError,
    names::FullName,
    sem::{
        Comment, CreateExtension, DropExtension, ExtensionMembershipChange, Kind,
        OwnershipIdentity, expand_relation_search_path,
    },
};
use std::sync::atomic::{AtomicU64, Ordering};

/// Read the kind at an exact qualified identity, without search-path expansion.
/// Mutation belongs exclusively to definition write/update operations.
pub trait ObjectInfoRead: SearchPathRead {
    /// Resolve a relation key in search-path order across both tables and views.
    fn resolve_relation_name(&self, name: &FullName) -> Option<FullName>;

    /// Scan this layer's named objects for external listing and inspection.
    /// Cost grows with the layer size. Internal analysis must use targeted lookups.
    fn local_named_objects(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName));

    /// Resolve an exact SQLite relation key using ASCII case-insensitive identifiers.
    fn sqlite_relation_identity(&self, name: &FullName) -> Option<FullName>;

    /// Relation kind, including inherited definitions.
    fn object_kind(&self, name: &FullName) -> Option<Kind>;
}

/// Identity of one installed extension in a catalog lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExtensionId(u64);

impl ExtensionId {
    pub(crate) fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("extension identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Retained description of an effective extension catalog entry.
pub struct ExtensionDefinition<'a> {
    id: ExtensionId,
    declaration: Option<&'a Extension>,
    schema: Option<&'a str>,
}

impl<'a> ExtensionDefinition<'a> {
    pub(crate) const fn new(
        id: ExtensionId,
        declaration: Option<&'a Extension>,
        schema: Option<&'a str>,
    ) -> Self {
        Self {
            id,
            declaration,
            schema,
        }
    }

    /// Identity of this installation.
    pub const fn id(&self) -> ExtensionId {
        self.id
    }

    /// SQL declaration of this extension, if retained.
    #[must_use]
    pub const fn declaration(&self) -> Option<&'a Extension> {
        self.declaration
    }

    /// Schema associated with the effective extension.
    #[must_use]
    pub const fn schema(&self) -> Option<&'a str> {
        self.schema
    }
}

/// Read extension existence in its separate database-wide namespace.
pub trait ExtensionInfoRead {
    /// Extension whose installation or update script is being analyzed, if any.
    fn active_extension(&self) -> Option<&str> {
        self.extension_name_by_id(self.active_extension_id()?)
    }

    #[cfg(test)]
    #[doc(hidden)]
    fn test_extensions(&self, access: FrozenCatalogAccess) -> Option<&ExtensionCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_extension_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ExtensionBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_extension_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ExtensionBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_extension_key(&self, access: FrozenCatalogAccess, id: ExtensionId)
    -> Option<&String>;

    /// Identity of the extension whose installation script is active.
    fn active_extension_id(&self) -> Option<ExtensionId>;

    /// Whether the current or inherited catalog contains this extension name.
    fn extension_exists(&self, name: &str) -> bool;

    /// Schema associated with the installed extension, when known.
    fn extension_schema(&self, _name: &str) -> Option<&str>;

    /// Effective extension entry, including installed extensions without SQL declarations.
    fn extension_definition(&self, _name: &str) -> Option<ExtensionDefinition<'_>>;

    /// Effective installation identified by its catalog identity.
    fn extension_definition_by_id(&self, id: ExtensionId) -> Option<ExtensionDefinition<'_>>;

    /// Name of the effective installation with this identity.
    fn extension_name_by_id(&self, id: ExtensionId) -> Option<&str>;

    /// Effective membership, respecting a local removal.
    fn extension_membership(&self, member: &OwnershipIdentity) -> Option<&str> {
        let id = self.extension_membership_id(member)?;
        self.extension_name_by_id(id)
    }

    /// Last recorded membership, including during removal of its extension.
    fn recorded_extension_membership(&self, member: &OwnershipIdentity) -> Option<&str> {
        self.extension_membership_history(member)
            .last()
            .filter(|change| change.is_add())
            .map(ExtensionMembershipChange::extension)
    }

    /// Resolved identity of the current owning extension.
    fn extension_membership_id(&self, member: &OwnershipIdentity) -> Option<ExtensionId> {
        let id = self
            .extension_membership_history(member)
            .last()
            .filter(|change| change.is_add())?
            .extension_id()?;
        self.extension_definition_by_id(id)?;
        Some(id)
    }

    /// Membership history, including removals, in application order.
    fn extension_membership_history(
        &self,
        _member: &OwnershipIdentity,
    ) -> &[ExtensionMembershipChange];
}

/// Apply validated extension catalog statements.
pub trait ExtensionInfoWrite: Sized {
    /// apply `create extension` to current schema
    fn apply_create_extension(
        self,
        create_extension: &CreateExtension,
    ) -> Result<Self, AnalysisError>;

    /// Apply a validated PostgreSQL DROP EXTENSION statement.
    fn apply_drop_extension(self, statement: &DropExtension) -> Result<Self, AnalysisError>;

    /// Publish a validated membership declaration.
    fn apply_extension_membership(&mut self, change: &ExtensionMembershipChange);
}

/// Apply validated object catalog statements.
pub trait ObjectInfoWrite: Sized {
    /// apply `comment` statement to current schema
    fn apply_comment(self, comment: &Comment) -> Result<Self, AnalysisError>;
}

fn relation_name_at(
    context: &(impl BaseParseContext + ?Sized),
    key: &FullName,
) -> Option<FullName> {
    if context.get_table_impl(key).is_some()
        || context.get_view_impl(key).is_some()
        || context.foreign_table(key).is_some()
    {
        Some(key.clone())
    } else {
        None
    }
}

pub(crate) fn resolve_relation_name(
    context: &(impl BaseParseContext + ?Sized),
    name: &FullName,
) -> Option<FullName> {
    expand_relation_search_path(context, name, |key| relation_name_at(context, key))
}
