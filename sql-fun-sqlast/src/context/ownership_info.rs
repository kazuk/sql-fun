use crate::{
    ast::ObjectKind,
    catalog_objects::{Function, Role, Schema},
    context::RoutineId,
    names::FullName,
    sem::{ObjectPrivilegeDeclaration, OwnedObjectDefinition, OwnershipIdentity},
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
    fn role_by_name(&self, _name: &str) -> Option<&Role> {
        None
    }
}

/// Exact catalog reads used for ownership analysis (no search-path expansion here).
pub trait OwnershipInfoRead {
    /// Ordered privilege declarations for a database-local large-object OID.
    fn large_object_privilege_declarations(&self, _oid: u32) -> &[ObjectPrivilegeDeclaration] {
        &[]
    }

    /// Effective routine identities available for schema-wide routine declarations.
    fn schema_routine_targets(&self, _schema: &str) -> Vec<OwnershipIdentity> {
        Vec::new()
    }

    /// Whether this namespace has a pinned PostgreSQL bootstrap identity.
    fn schema_is_system_required(&self, _name: &str) -> bool {
        false
    }

    /// Effective comment for an exact schema name across catalog layers.
    fn schema_comment(&self, _name: &str) -> Option<&str> {
        None
    }

    /// Retained schema DDL by exact global schema name.
    fn schema_definition(&self, _name: &str) -> Option<&Schema> {
        None
    }

    /// Return the current identity of a visible routine overload, or `None` if absent.
    fn routine_identity_by_id(&self, id: RoutineId) -> Option<OwnershipIdentity>;

    /// Retained routine DDL, one definition per exact input signature.
    fn routine_definitions(&self, _name: &FullName) -> Vec<Function> {
        Vec::new()
    }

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
    ) -> Vec<OwnedObjectDefinition> {
        Vec::new()
    }
}
