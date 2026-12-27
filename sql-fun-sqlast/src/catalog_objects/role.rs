//! Installed roles.

use crate::{
    context::ParseContext,
    sem::{Role as RoleDefinition, RoleMembershipDeclaration},
};

/// A role in the selected catalog.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Role {
    definition: RoleDefinition,
}

impl From<&str> for Role {
    fn from(name: &str) -> Self {
        Self {
            definition: RoleDefinition::from(name),
        }
    }
}

impl Role {
    pub(crate) fn from_definition(
        definition: &RoleDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            definition: definition.clone(),
        }
    }

    /// Exact role name, with SQL quoting already decoded.
    #[must_use]
    pub fn name(&self) -> &str {
        self.definition.name()
    }

    /// Role membership declarations in statement order.
    #[must_use]
    pub fn membership_declarations(&self) -> &[RoleMembershipDeclaration] {
        self.definition.membership_declarations()
    }

    pub(crate) fn append_membership(&mut self, declaration: &RoleMembershipDeclaration) {
        self.definition.append_membership(declaration);
    }
}
