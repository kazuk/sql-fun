use crate::{
    catalog_objects::Extension,
    names::FullName,
    sem::{ExtensionMembershipChange, Kind, OwnershipIdentity},
};
use std::sync::atomic::{AtomicU64, Ordering};

/// Read the kind at an exact qualified identity, without search-path expansion.
/// Mutation belongs exclusively to definition write/update operations.
pub trait ObjectInfoRead {
    /// Eligible relation names for ALL TABLES IN SCHEMA.
    fn schema_privilege_targets(&self, _schema: &str) -> Vec<FullName> {
        Vec::new()
    }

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
    /// Identity of the extension whose installation script is active.
    fn active_extension_id(&self) -> Option<ExtensionId>;

    /// Whether the current or inherited catalog contains this extension name.
    fn extension_exists(&self, name: &str) -> bool;

    /// Schema associated with the installed extension, when known.
    fn extension_schema(&self, _name: &str) -> Option<&str> {
        None
    }

    /// Effective extension entry, including installed extensions without SQL declarations.
    fn extension_definition(&self, _name: &str) -> Option<ExtensionDefinition<'_>> {
        None
    }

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
    ) -> &[ExtensionMembershipChange] {
        &[]
    }
}
