//! Configuration and storage for catalog ownership.

use crate::{
    ast::ObjectKind,
    catalog_objects::Role,
    names::FullName,
    sem::{OwnedObjectDefinition, OwnershipIdentity},
};

/// Roles derived from the current analysis metadata, independent of frozen configuration.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConfiguredRoles(std::collections::HashMap<String, Role>);
impl From<&::sql_fun_core::SqlFunMetadata> for ConfiguredRoles {
    fn from(metadata: &::sql_fun_core::SqlFunMetadata) -> Self {
        let mut roles = Self::default();
        if let Some(inventory) = metadata.roles() {
            for name in inventory.definitions::<String>() {
                roles.0.insert(name, Role::default());
            }
        }
        roles
    }
}
impl ConfiguredRoles {
    pub(crate) fn insert(&mut self, name: &str, role: Role) {
        self.0.insert(name.to_owned(), role);
    }

    pub(crate) fn role(&self, name: &str) -> Option<&Role> {
        self.0.get(name)
    }
}

/// Layer-local inventory for object classes without richer DDL representations.
#[derive(Clone, Debug, Default)]
pub(crate) struct OwnershipCatalog {
    roles: std::collections::HashMap<String, Role>,
    definitions: indexmap::IndexMap<OwnershipIdentity, OwnedObjectDefinition>,
    removed: std::collections::HashSet<OwnershipIdentity>,
}
impl OwnershipCatalog {
    pub(crate) fn insert_role(&mut self, name: &str, role: &Role) {
        self.roles.insert(name.to_owned(), role.clone());
    }
    pub(crate) fn role(&self, name: &str) -> Option<&Role> {
        self.roles.get(name)
    }
    pub(crate) fn insert(&mut self, definition: &OwnedObjectDefinition) {
        let identity = definition.identity();
        self.removed.remove(identity);
        // Replacing an overload moves it to the end of the candidate list.
        self.definitions.shift_remove(identity);
        self.definitions
            .insert(identity.clone(), definition.clone());
    }
    pub(crate) fn remove(&mut self, identity: &OwnershipIdentity) {
        self.definitions.shift_remove(identity);
        self.removed.insert(identity.clone());
    }

    pub(crate) fn is_removed(&self, identity: &OwnershipIdentity) -> bool {
        self.removed.contains(identity)
    }

    pub(crate) fn get(&self, identity: &OwnershipIdentity) -> Option<&OwnedObjectDefinition> {
        self.definitions.get(identity)
    }

    pub(crate) fn definitions(
        &self,
        kind: ObjectKind,
        name: &FullName,
    ) -> Vec<OwnedObjectDefinition> {
        self.definitions
            .values()
            .filter(|definition| {
                OwnershipIdentity::accepts_owner_kind(kind, definition.identity().kind())
                    && definition.identity().legacy_name() == Some(name)
            })
            .cloned()
            .collect()
    }
}
