//! Installed roles.

use crate::{
    context::ParseContext,
    sem::{Role as RoleDefinition, RoleMembershipDeclaration},
};

/// A role in the selected catalog.
#[derive(Clone, Debug, Default)]
pub struct Role {
    membership_declarations: Vec<RoleMembershipDeclaration>,
}

impl Role {
    pub(crate) fn from_definition(
        _definition: &RoleDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self::default()
    }

    /// Role membership declarations in statement order.
    #[must_use]
    pub fn membership_declarations(&self) -> &[RoleMembershipDeclaration] {
        &self.membership_declarations
    }

    pub(crate) fn append_membership(&mut self, declaration: &RoleMembershipDeclaration) {
        self.membership_declarations.push(declaration.clone());
    }
}
