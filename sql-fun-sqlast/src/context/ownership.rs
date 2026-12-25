//! Configuration and storage for catalog ownership.

use crate::{
    ast::ObjectKind,
    context::ForeignDataWrapperInfoRead,
    names::FullName,
    sem::{OwnedObjectDefinition, OwnershipIdentity, Role},
};

/// Roles derived from the current analysis metadata, independent of frozen configuration.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConfiguredRoles(std::collections::HashMap<String, Role>);
impl From<&::sql_fun_core::SqlFunMetadata> for ConfiguredRoles {
    fn from(metadata: &::sql_fun_core::SqlFunMetadata) -> Self {
        let mut roles = Self::default();
        if let Some(inventory) = metadata.roles() {
            for role in inventory.definitions::<Role>() {
                roles.0.insert(role.name().to_owned(), role);
            }
        }
        roles
    }
}
impl ConfiguredRoles {
    pub(crate) fn insert(&mut self, role: Role) {
        self.0.insert(role.name().to_owned(), role);
    }

    pub(crate) fn role(&self, name: &str) -> Option<&Role> {
        self.0.get(name)
    }
}

/// Layer-local inventory for object classes without richer DDL representations.
#[derive(Clone, Debug, Default)]
pub(crate) struct OwnershipCatalog {
    roles: std::collections::HashMap<String, Role>,
    definitions: Vec<OwnedObjectDefinition>,
    removed: std::collections::HashSet<OwnershipIdentity>,
}
impl OwnershipCatalog {
    pub(crate) fn insert_role(&mut self, role: &Role) {
        self.roles.insert(role.name().to_owned(), role.clone());
    }
    pub(crate) fn role(&self, name: &str) -> Option<&Role> {
        self.roles.get(name)
    }
    pub(crate) fn insert(&mut self, definition: &OwnedObjectDefinition) {
        self.definitions
            .retain(|existing| existing.identity() != definition.identity());
        self.removed.remove(definition.identity());
        self.definitions.push(definition.clone());
    }
    pub(crate) fn remove(&mut self, identity: &OwnershipIdentity) {
        self.definitions
            .retain(|definition| definition.identity() != identity);
        self.removed.insert(identity.clone());
    }

    pub(crate) fn is_removed(&self, identity: &OwnershipIdentity) -> bool {
        self.removed.contains(identity)
    }

    pub(crate) fn definitions(
        &self,
        context: &impl ForeignDataWrapperInfoRead,
        kind: ObjectKind,
        name: &FullName,
    ) -> Vec<OwnedObjectDefinition> {
        self.definitions
            .iter()
            .filter(|definition| {
                OwnershipIdentity::accepts_owner_kind(kind, definition.identity().kind())
                    && match definition.identity() {
                        OwnershipIdentity::Legacy(key) => key.name() == name,
                        OwnershipIdentity::ForeignDataWrapper(id) => {
                            context.foreign_data_wrapper_id(name.name().as_str()) == Some(*id)
                        }
                    }
            })
            .cloned()
            .collect()
    }
}
