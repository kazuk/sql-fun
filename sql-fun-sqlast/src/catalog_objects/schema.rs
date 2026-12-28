//! Installed schema state and its catalog mutations.
use crate::{
    context::ParseContext,
    sem::{CreateSchema, ObjectPrivilegeDeclaration, OwnerSpecification},
};

/// An installed schema.
#[derive(Debug, Clone)]
pub struct Schema {
    owner: Option<OwnerSpecification>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

impl Schema {
    pub(crate) fn from_create_schema(dto: &CreateSchema, _context: &impl ParseContext) -> Self {
        Self {
            owner: dto.owner().cloned(),
            privilege_declarations: Vec::new(),
        }
    }

    pub(crate) const fn bootstrap() -> Self {
        Self {
            owner: None,
            privilege_declarations: Vec::new(),
        }
    }

    /// Current owner, if supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }
}
