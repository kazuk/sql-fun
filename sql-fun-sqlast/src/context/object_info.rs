use crate::{
    names::FullName,
    sem::{CreateExtension, ExtensionMembershipChange, Kind, OwnershipIdentity},
};

/// Read the kind at an exact qualified identity, without search-path expansion.
/// Mutation belongs exclusively to definition write/update operations.
pub trait ObjectInfoRead {
    /// Eligible relation names for ALL TABLES IN SCHEMA.
    fn schema_privilege_targets(&self, _schema: &str) -> Vec<FullName> {
        Vec::new()
    }
    /// Materialized views requiring owner checks for a tablespace move.
    fn tablespace_candidates(&self, _space: &str) -> Vec<FullName> {
        Vec::new()
    }
    /// Other tables in the namespace that already use a constraint name.
    fn constraint_owners(&self, _target: &FullName, _name: &str) -> Vec<FullName> {
        Vec::new()
    }

    /// Relation kind, including inherited definitions.
    fn object_kind(&self, name: &FullName) -> Option<Kind>;
}

/// Retained description of an effective extension catalog entry.
pub struct ExtensionDefinition<'a> {
    declaration: Option<&'a CreateExtension>,
    schema: Option<&'a str>,
}

impl<'a> ExtensionDefinition<'a> {
    pub(crate) const fn new(
        declaration: Option<&'a CreateExtension>,
        schema: Option<&'a str>,
    ) -> Self {
        Self {
            declaration,
            schema,
        }
    }

    /// SQL declaration of this extension, if retained.
    #[must_use]
    pub const fn declaration(&self) -> Option<&'a CreateExtension> {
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

    /// Effective membership, respecting a local removal.
    fn extension_membership(&self, member: &OwnershipIdentity) -> Option<&str> {
        self.extension_membership_history(member)
            .last()
            .filter(|change| change.is_add())
            .map(ExtensionMembershipChange::extension)
    }

    /// Membership history, including removals, in application order.
    fn extension_membership_history(
        &self,
        _member: &OwnershipIdentity,
    ) -> &[ExtensionMembershipChange] {
        &[]
    }
}
