use crate::{
    ast::ObjectKind,
    names::FullName,
    sem::{
        CreateFunction, CreateSchema, ObjectPrivilegeDeclaration, OwnedObjectDefinition,
        OwnershipIdentity, Role,
    },
};

/// Exact-name role lookup supplied by the explicitly selected analysis environment.
pub trait RoleInfoRead {
    /// Explicitly registered semantic roles, independent of project configuration.
    /// Layered contexts use this to preserve registrations without inheriting a
    /// frozen catalog's historical configured inventory. Providers that include
    /// project-configured roles in `role_by_name` must override this method to
    /// exclude those entries; the default preserves existing semantic providers.
    fn registered_role_by_name(&self, name: &str) -> Option<&Role> {
        self.role_by_name(name)
    }

    /// Missing roles remain missing; implementations must not fabricate a role.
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

    /// Effective schema binding by current name.
    fn schema_entry(&self, _name: &str) -> Option<&SchemaEntry> {
        None
    }
    /// Current key of a visible schema.
    fn schema_key(&self, _id: SchemaId) -> Option<&String> {
        None
    }
    /// Resolve a schema for dependency registration.
    fn schema_id(&self, name: &str) -> Option<SchemaId> {
        Some(self.schema_entry(name)?.id)
    }
    /// Retained schema DDL by exact global schema name.
    fn schema_definition(&self, name: &str) -> Option<&CreateSchema> {
        Some(self.schema_entry(name)?.definition())
    }

    /// Retained routine DDL, one definition per exact input signature.
    fn routine_definitions(&self, _name: &FullName) -> Vec<CreateFunction> {
        Vec::new()
    }

    /// Read the effective declaration for an already bound routine identity.
    fn exact_routine_definition(&self, identity: &OwnershipIdentity) -> Option<CreateFunction> {
        self.routine_definitions(identity.name())
            .into_iter()
            .find(|definition| definition.ownership_identity(identity.name()) == *identity)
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

/// Stable identity of one schema creation across catalog layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SchemaId(u64);

/// Schema identity and original DDL, independent of the current binding.
#[derive(Clone, Debug)]
pub struct SchemaEntry {
    id: SchemaId,
    definition: CreateSchema,
}

impl SchemaEntry {
    pub(super) const fn id(&self) -> SchemaId {
        self.id
    }
    pub(super) const fn definition(&self) -> &CreateSchema {
        &self.definition
    }
    pub(super) const fn definition_mut(&mut self) -> &mut CreateSchema {
        &mut self.definition
    }

    pub(super) fn new(definition: CreateSchema) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        let id = loop {
            let next = current
                .checked_add(1)
                .expect("schema identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break current,
                Err(observed) => current = observed,
            }
        };
        Self {
            id: SchemaId(id),
            definition,
        }
    }
}
