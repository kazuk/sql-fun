use crate::catalog_objects::Type;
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
    pub(super) const fn catalog_number(self) -> u64 {
        self.0
    }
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
    fn type_definition_impl(&self, id: TypeId) -> Option<&Type> {
        self.type_declaration_impl(id)
            .map(|(_, definition)| definition)
    }

    /// Resolve the declaration and its current name together through catalog layers.
    #[doc(hidden)]
    fn type_declaration_impl(&self, _id: TypeId) -> Option<(&FullName, &Type)> {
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
    fn get_type_impl(&self, key: &FullName) -> Option<&Type>;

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
    fn replace_type_settings(&mut self, name: &FullName, definition: &Type);

    /// Move a validated type definition and its catalog references.
    fn rename_type(&mut self, _old: &FullName, _new: &FullName) -> Result<(), AnalysisError> {
        Err(AnalysisError::unexpected_input_error(
            "type rename requires a writable schema catalog",
        ))
    }

    /// register enum type
    fn insert_create_enum(&mut self, name: &FullName, create_enum_type: &CreateEnum);
}

pub(in crate::context) use crate::context::schema_file_context::layered_map::type_catalog::TypeMap;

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
) -> Option<&'a Type> {
    match reference {
        TypeReference::Bound(bound) => context.type_definition_impl(bound.id()),
        TypeReference::Unresolved(_) => context.get_type(reference.full_name()?),
        TypeReference::Failed(_) | TypeReference::Dynamic(_) => None,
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
        let domain = match base.type_definition() {
            Some(TypeDefinition::Domain(domain)) => domain,
            Some(_) => return Some(base),
            None => {
                let Some(domain) = type_reference_definition(context, base)?.domain() else {
                    return Some(base);
                };
                domain
            }
        };
        base = domain.base_type()?;
    }
}
