use crate::{
    ast::ObjectKind,
    catalog_objects::{Function, Role, Schema},
    context::{FrozenCatalogAccess, RoutineId},
    error::AnalysisError,
    names::FullName,
    sem::{
        AlterOwner, ObjectPrivilegeChange, ObjectPrivilegeDeclaration, OwnedObjectDefinition,
        OwnershipIdentity, Role as RoleDefinition, RoleMembershipDeclaration,
    },
};

/// Exact-name role lookup supplied by the explicitly selected analysis environment.
pub trait RoleInfoRead {
    /// Explicitly registered catalog roles, independent of project configuration.
    /// Layered contexts use this to preserve registrations without inheriting a
    /// frozen catalog's historical configured inventory. Providers that include
    /// project-configured roles in `role_by_name` must override this method to
    /// exclude those entries; the default preserves existing semantic providers.
    fn registered_role_by_name(&self, name: &str) -> Option<&Role> {
        self.role_by_name(name)
    }

    /// A successful lookup binds the exact supplied name. Missing roles remain
    /// missing; implementations must not fabricate a role.
    fn role_by_name(&self, _name: &str) -> Option<&Role>;
}

/// Exact catalog reads used for ownership analysis (no search-path expansion here).
pub trait OwnershipInfoRead {
    #[doc(hidden)]
    fn frozen_exact_ownership(
        &self,
        access: FrozenCatalogAccess,
        identity: &OwnershipIdentity,
    ) -> Option<&OwnedObjectDefinition>;

    /// Ordered privilege declarations for a database-local large-object OID.
    fn large_object_privilege_declarations(&self, _oid: u32) -> &[ObjectPrivilegeDeclaration];

    /// Whether this namespace has a pinned PostgreSQL bootstrap identity.
    fn schema_is_system_required(&self, _name: &str) -> bool;

    /// Effective comment for an exact schema name across catalog layers.
    fn schema_comment(&self, _name: &str) -> Option<&str>;

    /// Retained schema DDL by exact global schema name.
    fn schema_definition(&self, _name: &str) -> Option<&Schema>;

    /// Return the current identity of a visible routine overload, or `None` if absent.
    fn routine_identity_by_id(&self, id: RoutineId) -> Option<OwnershipIdentity>;

    /// Retained routine DDL, one definition per exact input signature.
    fn routine_definitions(&self, _name: &FullName) -> Vec<Function>;

    /// Read the effective declaration for an already bound routine identity.
    fn exact_routine_definition(&self, identity: &OwnershipIdentity) -> Option<Function> {
        let name = identity.legacy_name()?;
        self.routine_definitions(name)
            .into_iter()
            .find(|definition| definition.ownership_identity(name) == *identity)
    }

    /// Existing definitions of the requested class at this exact name.
    /// ROUTINE includes functions and procedures. Return one item per overload.
    fn ownership_definitions(
        &self,
        _kind: ObjectKind,
        _name: &FullName,
    ) -> Vec<OwnedObjectDefinition>;
}

/// Apply validated role catalog statements.
pub trait RoleInfoWrite: Sized {
    /// Register a role explicitly supplied by the caller's catalog inventory.
    fn insert_role(&mut self, role: &RoleDefinition);

    /// Apply role membership after complete semantic validation.
    fn apply_role_membership(
        self,
        _declaration: &RoleMembershipDeclaration,
    ) -> Result<Self, AnalysisError>;
}

/// Apply validated ownership catalog statements.
pub trait OwnershipInfoWrite: Sized {
    /// Register an existing object of a class without a richer retained DDL model.
    /// This establishes existence, never an implicit consequence of ALTER OWNER.
    fn insert_owned_object(&mut self, definition: &OwnedObjectDefinition);

    /// Apply a resolved ownership change. Invalid outcomes leave the catalog unchanged.
    fn apply_alter_owner(self, alter_owner: &AlterOwner) -> Result<Self, AnalysisError>;

    /// Apply object privilege declarations after complete semantic validation.
    fn apply_object_privileges(
        self,
        _change: &ObjectPrivilegeChange,
    ) -> Result<Self, AnalysisError>;
}
