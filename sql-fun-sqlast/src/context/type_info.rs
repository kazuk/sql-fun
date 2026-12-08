use crate::sem::TableId;
use crate::{
    context::BaseParseContext,
    error::AnalysisError,
    names::{FullName, TableName},
    sem::{CreateCompositeType, CreateDomain, CreateEnum, DropType, TypeDefinition, TypeReference},
};

/// Identity allocated for a nominal type declaration in an in-memory catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TypeId(u64);

impl TypeId {
    pub(crate) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("type identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// get type definition
pub trait TypeInfoRead {
    /// Identity of the nominal declaration visible under this catalog name.
    #[doc(hidden)]
    fn type_id_impl(&self, _name: &FullName) -> Option<TypeId> {
        None
    }

    /// Current scalar declaration name for this identity.
    #[doc(hidden)]
    fn type_name_impl(&self, id: TypeId) -> Option<&FullName> {
        self.type_declaration_impl(id).map(|(name, _)| name)
    }

    /// Definition for this declaration in the active catalog layer.
    #[doc(hidden)]
    fn type_definition_impl(&self, id: TypeId) -> Option<&TypeDefinition> {
        self.type_declaration_impl(id)
            .map(|(_, definition)| definition)
    }

    /// Resolve the declaration and its current name together through catalog layers.
    #[doc(hidden)]
    fn type_declaration_impl(&self, _id: TypeId) -> Option<(&FullName, &TypeDefinition)> {
        None
    }

    /// Actual catalog name of an ordinary generated array.
    #[doc(hidden)]
    fn generated_array_name_impl(&self, _element: TypeId) -> Option<&FullName> {
        None
    }

    /// Enumerate catalog type identities for deferred type relationships.
    /// Definitions and unrelated catalog objects are not copied.
    fn type_references(&self) -> Vec<TypeReference>;

    /// Nominal definitions owned by this layer, excluding shell declarations.
    fn local_type_references(&self) -> Vec<TypeReference> {
        Vec::new()
    }

    /// get type by name
    fn get_type_impl(&self, key: &FullName) -> Option<&TypeDefinition>;

    /// Resolve a qualified PostgreSQL array catalog name to its array identity.
    fn array_type_by_catalog_name(&self, _key: &FullName) -> Option<TypeReference> {
        None
    }

    /// Return the recorded PostgreSQL array catalog name for a builtin element type.
    /// Generated names inferred for SQL declarations are excluded.
    fn builtin_array_catalog_name(&self, _element: &FullName) -> Option<FullName> {
        None
    }

    /// Whether a builtin has a default B-tree comparison implementation,
    /// including PostgreSQL binary-compatible operator-class input types.
    /// `Some(true)` and `Some(false)` are catalog-backed answers; `None` means
    /// the provider lacks the knowledge needed to answer for this identity.
    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool>;

    /// Element type for semantic array operations, including PostgreSQL catalog vectors.
    /// A named vector retains its identity and has no ordinary array qualifier.
    fn get_array_item_type(&self, type_name: &TypeReference) -> Option<TypeReference>;
}

/// store and update type info
pub trait TypeInfoWrite
where
    Self: Sized,
{
    /// Apply a validated type drop to the current catalog layer.
    fn apply_drop_type(self, drop: &DropType) -> Result<Self, AnalysisError>;

    /// Register the row type of a table.
    fn insert_table_ref_type(&mut self, name: &TableName, id: TableId);

    /// register enum type
    fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &CreateCompositeType,
    );

    /// insert create domain statement
    fn insert_create_domain(&mut self, name: &FullName, create_domain: &CreateDomain);

    /// Publish a PostgreSQL shell or its completed base definition.
    fn insert_shell_or_base_type(&mut self, name: &FullName, definition: &TypeDefinition);

    /// Replace the existing type definition after a validated settings change.
    fn replace_type_settings(&mut self, name: &FullName, definition: &TypeDefinition);

    /// Move a validated type definition and its catalog references.
    fn rename_type(&mut self, _old: &FullName, _new: &FullName) -> Result<(), AnalysisError> {
        Err(AnalysisError::unexpected_input_error(
            "type rename requires a writable schema catalog",
        ))
    }

    /// register enum type
    fn insert_create_enum(&mut self, name: &FullName, create_enum_type: &CreateEnum);
}

#[derive(Clone, Debug, Default)]
pub(in crate::context) struct TypeDefinitionCollection {
    names: std::collections::HashMap<FullName, TypeId>,
    declarations: std::collections::HashMap<TypeId, (FullName, TypeDefinition)>,
}

impl TypeDefinitionCollection {
    pub(in crate::context) fn remove_definition(&mut self, name: &FullName) {
        if let Some(id) = self.names.remove(name) {
            self.declarations.remove(&id);
        }
    }

    pub(in crate::context) fn local_id(&self, name: &FullName) -> Option<TypeId> {
        self.names.get(name).copied()
    }

    pub(in crate::context) fn declaration(
        &self,
        id: TypeId,
    ) -> Option<(&FullName, &TypeDefinition)> {
        self.declarations
            .get(&id)
            .map(|(name, definition)| (name, definition))
    }

    pub(in crate::context) fn store_definition(
        &mut self,
        name: &FullName,
        definition: TypeDefinition,
        id: Option<TypeId>,
    ) {
        let id = id.unwrap_or_else(TypeId::allocate);
        if let Some((previous, _)) = self.declarations.get(&id) {
            self.names.remove(previous);
        }
        if let Some(previous) = self.local_id(name) {
            self.declarations.remove(&previous);
        }
        self.names.insert(name.clone(), id);
        self.declarations.insert(id, (name.clone(), definition));
    }

    pub(in crate::context) fn bind(&self, reference: TypeReference) -> TypeReference {
        let TypeReference::Unresolved(name) = &reference else {
            return reference;
        };
        let id = self.local_id(name.full_name());
        if let Some(id) = id {
            TypeReference::bound(id, reference.is_array() == Some(true))
        } else {
            reference
        }
    }

    pub(in crate::context) fn bind_signature_type(&self, name: &str) -> TypeReference {
        let reference = TypeReference::from_master_type_name(name);
        self.bind_signature_reference(reference)
    }

    pub(in crate::context) fn bind_signature_reference(
        &self,
        reference: TypeReference,
    ) -> TypeReference {
        if reference.is_signature_placeholder() {
            reference
        } else {
            self.bind(reference)
        }
    }

    pub(in crate::context) fn visit_names(&self, mut visit: impl FnMut(&FullName)) {
        for (name, _) in self.declarations.values() {
            visit(name);
        }
    }

    pub(in crate::context) fn iter(&self) -> impl Iterator<Item = (&FullName, &TypeDefinition)> {
        self.declarations
            .values()
            .map(|(name, definition)| (name, definition))
    }

    pub(in crate::context) fn definition(&self, id: TypeId) -> Option<&TypeDefinition> {
        self.declarations.get(&id).map(|(_, definition)| definition)
    }

    pub(in crate::context) fn definition_named(&self, name: &FullName) -> Option<&TypeDefinition> {
        self.definition(self.local_id(name)?)
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::context) struct GeneratedArrayNames {
    by_element: std::collections::HashMap<TypeId, FullName>,
    by_name: std::collections::HashMap<FullName, TypeId>,
}

impl GeneratedArrayNames {
    pub(in crate::context) fn array_name(&self, element: TypeId) -> Option<&FullName> {
        self.by_element.get(&element)
    }

    pub(in crate::context) fn element_id(&self, name: &FullName) -> Option<TypeId> {
        self.by_name.get(name).copied()
    }

    pub(in crate::context) fn remove(&mut self, element: TypeId) {
        if let Some(name) = self.by_element.remove(&element) {
            self.by_name.remove(&name);
        }
    }

    pub(in crate::context) fn insert(&mut self, element: TypeId, name: FullName) {
        if let Some(previous) = self.by_element.insert(element, name.clone()) {
            self.by_name.remove(&previous);
        }
        self.by_name.insert(name, element);
    }
}

pub(super) fn type_reference_definition<'a>(
    context: &'a impl BaseParseContext,
    reference: &'a TypeReference,
) -> Option<&'a TypeDefinition> {
    match reference {
        TypeReference::Bound(bound) => context.type_definition_impl(bound.id()),
        TypeReference::Unresolved(_) => context.get_type(reference.full_name()?),
        TypeReference::Failed(_) => None,
        TypeReference::Dynamic(_) => reference.type_definition(),
    }
}

pub(super) fn composite_member_base<'a>(
    context: &'a impl BaseParseContext,
    reference: &'a TypeReference,
) -> Option<&'a TypeReference> {
    let mut base = reference;
    let mut visited = std::collections::HashSet::new();
    loop {
        if base.is_array() == Some(true) {
            return Some(base);
        }
        if !visited.insert(base) {
            return None;
        }
        let definition = type_reference_definition(context, base)?;
        if !definition.is_domain() {
            return Some(base);
        }
        base = definition.domain_base()?;
    }
}
