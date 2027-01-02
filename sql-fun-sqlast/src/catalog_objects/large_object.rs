//! Retained PostgreSQL large-object privileges, keyed by database-local OID.

use crate::{
    context::ParseContext,
    sem::{ObjectPrivilegeChange, ObjectPrivilegeDeclaration},
};

/// The retained catalog state for a PostgreSQL large-object OID.
#[derive(Clone, Debug)]
pub struct LargeObject {
    oid: u32,
    privileges: Vec<ObjectPrivilegeDeclaration>,
}

impl LargeObject {
    pub(crate) fn from_privilege_change(
        change: &ObjectPrivilegeChange,
        oid: u32,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            oid,
            privileges: vec![change.declaration().clone()],
        }
    }

    pub(crate) const fn oid(&self) -> &u32 {
        &self.oid
    }

    pub(crate) fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privileges
    }

    pub(crate) fn append_privileges(&mut self, update: &Self) {
        assert_eq!(self.oid, update.oid);
        self.privileges.extend(update.privileges.iter().cloned());
    }
}
