use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    error::AnalysisError,
    names::{FullName, TableName},
    sem::{CreateCompositeType, CreateDomain, CreateEnum, TypeDefinition, TypeReference},
};

/// An opaque, in-memory identifier for a catalog type declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TypeId(u64);

impl TypeId {
    pub(crate) fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("type identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

/// A nominal reference bound within a catalog. The array qualifier
/// distinguishes an ordinary generated array from its element declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ResolvedTypeReference {
    id: TypeId,
    array: bool,
}

impl ResolvedTypeReference {
    pub(crate) fn bind(
        context: &(impl TypeInfoRead + ?Sized),
        reference: &TypeReference,
    ) -> Option<Self> {
        if reference.is_dynamic() {
            return None;
        }
        Some(Self {
            id: context.type_id(reference.full_name()?)?,
            array: reference.is_array() == Some(true),
        })
    }

    pub(crate) fn definition(
        self,
        context: &(impl TypeInfoRead + ?Sized),
    ) -> Option<&TypeDefinition> {
        context.type_definition_by_id(self.id)
    }

    pub(crate) fn named_reference(
        self,
        context: &(impl TypeInfoRead + ?Sized),
    ) -> Option<TypeReference> {
        self.definition(context)?;
        let name = context.type_name_by_id(self.id)?;
        if context.type_id(name) != Some(self.id) {
            return None;
        }
        Some(TypeReference::concrete_type_ref(name, self.array))
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CatalogTypeKey {
    Bound(ResolvedTypeReference),
    Name(TypeReference),
}

impl CatalogTypeKey {
    pub(crate) fn from_reference(
        context: &(impl TypeInfoRead + ?Sized),
        reference: &TypeReference,
    ) -> Self {
        match ResolvedTypeReference::bind(context, reference) {
            Some(bound) => Self::Bound(bound),
            None => Self::Name(reference.clone()),
        }
    }

    pub(crate) fn reference(
        &self,
        context: &(impl TypeInfoRead + ?Sized),
    ) -> Option<TypeReference> {
        match self {
            Self::Bound(bound) => bound.named_reference(context),
            Self::Name(reference) => Some(reference.clone()),
        }
    }
}

/// get type definition
pub trait TypeInfoRead {
    /// Look up the identity of a declaration by its effective catalog name.
    fn type_id(&self, _key: &FullName) -> Option<TypeId> {
        None
    }

    /// Read the current definition for an identity in this catalog.
    fn type_definition_by_id(&self, _id: TypeId) -> Option<&TypeDefinition> {
        None
    }

    /// Read the effective qualified catalog name for the declaration.
    fn type_name_by_id(&self, id: TypeId) -> Option<&FullName> {
        self.type_definition_by_id(id)?.full_name()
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
    /// insert table reference composite type
    fn insert_table_ref_type(&mut self, name: &TableName);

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
