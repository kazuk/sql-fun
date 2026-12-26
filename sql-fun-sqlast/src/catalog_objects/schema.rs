//! Installed schema state and its catalog mutations.
use crate::{
    context::ParseContext,
    sem::{CreateSchema, ObjectPrivilegeDeclaration, OwnerSpecification, SemAst},
};

/// An installed schema.
#[derive(Debug, Clone)]
pub struct Schema(CreateSchema);

impl Schema {
    pub(crate) const fn from_create_schema(
        dto: CreateSchema,
        _context: &impl ParseContext,
    ) -> Self {
        Self(dto)
    }

    pub(crate) fn bootstrap(name: &str) -> Self {
        Self(CreateSchema::new(name, &[]))
    }

    /// Name retained from the declaration.
    #[must_use]
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Whether the establishing statement included IF NOT EXISTS.
    pub const fn if_not_exists(&self) -> bool {
        self.0.if_not_exists()
    }

    /// Current owner, if supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.0.owner()
    }

    /// Embedded statements in declaration order.
    pub fn elements(&self) -> &[SemAst] {
        self.0.elements()
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        self.0.privilege_declarations()
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.0.change_owner(owner);
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.0.append_privilege(declaration);
    }
}
