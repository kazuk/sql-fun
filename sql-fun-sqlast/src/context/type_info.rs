use crate::{
    ast::Dialect,
    context::{FrozenCatalogAccess, ParseContext, SearchPathRead},
    sem::{Kind, SourcePathWithSpan, expand_type_search_path},
};
use ::sql_fun_core::analysis_problem::AnalysisProblem;

pub(in crate::context) use crate::context::schema_file_context::layered_map::type_catalog::TypeMap;

use crate::{
    StringSpan,
    catalog_objects::Type,
    context::{
        BaseParseContext, DiagnosticContext, GetSourcePathWithSpan, GetSourcePathWithSpanOpt,
    },
    error::AnalysisError,
    names::{FullName, TableName},
    sem::{
        CreateCompositeType, CreateDomain, CreateEnum, DropType, TableId, TypeDefinition,
        TypeReference, problem::CreationProblem,
    },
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
pub trait TypeInfoRead: SearchPathRead {
    /// get type by name
    fn get_type(&self, key: &FullName) -> Option<&Type> {
        self.get_declared_type(key)
            .filter(|definition| !definition.is_shell())
    }

    /// Look up a declared type, including an incomplete PostgreSQL shell.
    fn get_declared_type(&self, key: &FullName) -> Option<&Type> {
        expand_type_search_path(self, key, |k| self.get_type_impl(k))
    }

    /// Resolve a type to the exact qualified catalog key selected by the search path.
    fn resolve_type_name(&self, name: &FullName) -> Option<FullName> {
        self.resolve_declared_type_name(name, false)
    }

    /// Resolve a function signature's type, allowing a scalar shell when requested.
    fn resolve_declared_type_name(&self, name: &FullName, allow_shell: bool) -> Option<FullName> {
        expand_type_search_path(self, name, |key| {
            Some((key.clone(), self.get_type_impl(key)?))
        })
        .filter(|(_, definition)| allow_shell || !definition.is_shell())
        .map(|(key, _)| key)
    }

    /// Resolve a written signature type, including PostgreSQL array catalog names.
    fn resolve_signature_type(
        &self,
        name: &FullName,
        array: bool,
        allow_shell: bool,
    ) -> Option<TypeReference> {
        resolve_type_reference(self, name, array, allow_shell, true)
    }

    /// Compare type references against this catalog's nominal identities.
    #[doc(hidden)]
    fn same_catalog_type(&self, left: &TypeReference, right: &TypeReference) -> bool {
        if left.binding_failed() || right.binding_failed() {
            return false;
        }
        if left == right {
            return true;
        }
        let key = |reference: &TypeReference| match reference {
            TypeReference::Bound(reference) => Some((reference.id(), reference.is_array())),
            _ => Some((
                self.type_id_impl(reference.full_name()?)?,
                reference.is_array()?,
            )),
        };
        key(left).is_some_and(|identity| key(right) == Some(identity))
    }

    /// Compare two exact signatures, including missing argument positions.
    #[doc(hidden)]
    fn same_catalog_signature(
        &self,
        left: &[Option<TypeReference>],
        right: &[Option<TypeReference>],
    ) -> bool {
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(left, right)| match (left, right) {
                    (Some(left), Some(right)) => self.same_catalog_type(left, right),
                    (None, None) => true,
                    _ => false,
                })
    }

    /// Return the originating SQL statement for an exact catalog type name.
    ///
    /// Generated array aliases use the effective element type's origin.
    /// Definitions without originating SQL return no location.
    fn type_creation_location(&self, name: &FullName) -> Option<&SourcePathWithSpan>;

    /// Canonicalize a concrete reference through the search path; preserve owned definitions.
    fn canonicalize_type_ref(&self, type_ref: &TypeReference) -> Option<TypeReference> {
        if type_ref.is_dynamic() || matches!(type_ref, TypeReference::Bound(_)) {
            return Some(type_ref.clone());
        }
        let name = type_ref.full_name()?;
        let array = type_ref.is_array().unwrap_or(false);
        resolve_type_reference(self, name, array, false, false)
    }

    /// Identity of the declaration visible under a resolved catalog name.
    fn catalog_type_id(&self, name: &FullName) -> Option<TypeId> {
        self.type_id_impl(name)
    }

    /// Current scalar declaration name in this analysis catalog.
    fn catalog_type_name(&self, id: TypeId) -> Option<&FullName> {
        self.type_name_impl(id)
    }

    /// Definition of the nominal type in this analysis catalog.
    fn catalog_type_definition(&self, id: TypeId) -> Option<&Type> {
        self.type_definition_impl(id)
    }

    /// Look up an installed type. Structural references own their definitions.
    fn type_reference_definition<'a>(&'a self, reference: &'a TypeReference) -> Option<&'a Type> {
        type_reference_definition(self, reference)
    }

    /// Follow domains to the type that determines member projection.
    fn composite_member_base<'a>(
        &'a self,
        reference: &'a TypeReference,
    ) -> Option<&'a TypeReference> {
        composite_member_base(self, reference)
    }

    /// Resolve a written type with the existing dialect and search-path rules.
    fn resolve_bound_type(&self, written: &TypeReference) -> Option<TypeReference>
    where
        Self: ParseContext,
    {
        self.canonicalize_type_ref(written)
            .map(|reference| reference.bind_in(self))
            .filter(|reference| !reference.binding_failed())
    }

    #[doc(hidden)]
    fn frozen_type_entry(&self, access: FrozenCatalogAccess, name: &FullName) -> Option<&Type>;

    /// Identity of the nominal declaration visible under this catalog name.
    #[doc(hidden)]
    fn type_id_impl(&self, _name: &FullName) -> Option<TypeId>;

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
    fn type_declaration_impl(&self, _id: TypeId) -> Option<(&FullName, &Type)>;

    /// Actual catalog name of an ordinary generated array.
    #[doc(hidden)]
    fn generated_array_name_impl(&self, _element: TypeId) -> Option<&FullName>;

    /// Enumerate catalog type identities for deferred type relationships.
    /// Definitions and unrelated catalog objects are not copied.
    fn type_references(&self) -> Vec<TypeReference>;

    /// Nominal definitions owned by this layer, excluding shell declarations.
    fn local_type_references(&self) -> Vec<TypeReference>;

    /// get type by name
    fn get_type_impl(&self, key: &FullName) -> Option<&Type>;

    /// Resolve a qualified PostgreSQL array catalog name to its array identity.
    fn array_type_by_catalog_name(&self, _key: &FullName) -> Option<TypeReference>;

    /// Return the recorded PostgreSQL array catalog name for a builtin element type.
    /// Generated names inferred for SQL declarations are excluded.
    fn builtin_array_catalog_name(&self, _element: &FullName) -> Option<FullName>;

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
    /// apply `create type` (composite type) to current schema
    fn apply_create_comp_type(
        mut self,
        create_comp_type: &CreateCompositeType,
    ) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        let Some(name) = create_comp_type.name() else {
            create_comp_type.raise_registration_error()?;
            #[allow(
                unreachable_code,
                reason = "Rust 1.100 recognizes the preceding Infallible result"
            )]
            AnalysisError::never()
        };
        if self.dialect() == Dialect::postgres() && !create_comp_type.declarations_can_apply() {
            return Ok(self);
        }
        let name = self.apply_default_schema(name)?;
        if !self.permits_type_creation(&name)? {
            return Ok(self);
        }
        if !self.permits_relation_creation(&name, Kind::composite_type(), false, false)? {
            return Ok(self);
        }
        let definition = create_comp_type
            .clone()
            .with_creation_location(self.get_source_path_with_span());
        self.insert_create_composite_type(&name, &definition);
        Ok(self)
    }

    /// apply `create domain` to current schema
    fn apply_create_domain(mut self, create_domain: &CreateDomain) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        if self.dialect() == Dialect::postgres() && !create_domain.declarations_can_apply() {
            return Ok(self);
        }
        let name = self.apply_default_schema(create_domain.name())?;
        if !self.permits_type_creation(&name)? {
            return Ok(self);
        }
        let definition = create_domain
            .clone()
            .with_creation_location(self.get_source_path_with_span());
        self.insert_create_domain(&name, &definition);
        Ok(self)
    }

    /// apply `create type as enum` statement to  current schema
    fn apply_create_enum(mut self, create_enum_type: &CreateEnum) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        let name = self.apply_default_schema(create_enum_type.name())?;
        if !self.permits_type_creation(&name)? {
            return Ok(self);
        }
        let definition = create_enum_type
            .clone()
            .with_creation_location(self.get_source_path_with_span());
        self.insert_create_enum(&name, &definition);
        Ok(self)
    }

    /// Validate a separate PostgreSQL type-name namespace without publishing a definition.
    fn permits_type_creation(&mut self, name: &FullName) -> Result<bool, AnalysisError>
    where
        Self: TypeInfoRead + DiagnosticContext + GetSourcePathWithSpanOpt,
    {
        if self.get_type_impl(name).is_some() {
            let span = self
                .get_source_path_with_span()
                .map_or(StringSpan::default(), |source| *source.span());
            self.report_problem(AnalysisProblem::creation(CreationProblem::named(
                name, "type", &span,
            )))?;
            Ok(false)
        } else {
            Ok(true)
        }
    }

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

    /// Move a type identified during analysis and its optional generated array.
    fn move_type_to_schema(
        &mut self,
        id: TypeId,
        new: &FullName,
        array_destination: Option<&FullName>,
    ) -> Result<(), AnalysisError>;

    /// register enum type
    fn insert_create_enum(&mut self, name: &FullName, create_enum_type: &CreateEnum);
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
    context: &'a (impl TypeInfoRead + ?Sized),
    reference: &'a TypeReference,
) -> Option<&'a Type> {
    match reference {
        TypeReference::Bound(bound) => context.type_definition_impl(bound.id()),
        TypeReference::Unresolved(_) => context.get_type(reference.full_name()?),
        TypeReference::Failed(_) | TypeReference::Dynamic(_) => None,
    }
}

pub(super) fn composite_member_base<'a>(
    context: &'a (impl TypeInfoRead + ?Sized),
    reference: &'a TypeReference,
) -> Option<&'a TypeReference> {
    reference.composite_member_base(|base| type_reference_definition(context, base))
}

fn resolve_type_reference(
    context: &(impl TypeInfoRead + ?Sized),
    name: &FullName,
    array: bool,
    allow_shell: bool,
    require_array_type: bool,
) -> Option<TypeReference> {
    expand_type_search_path(context, name, |key| {
        if let Some(reference) = context.array_type_by_catalog_name(key) {
            return Some(if array { None } else { Some(reference) });
        }
        let definition = context.get_type_impl(key)?;
        let valid = if array && require_array_type {
            definition.has_postgres_array_type()
        } else {
            allow_shell || !definition.is_shell()
        };
        // An unusable type still shadows later schemas.
        Some(if valid {
            Some(TypeReference::concrete_type_ref(key, array))
        } else {
            None
        })
    })
    .flatten()
}

pub(crate) fn type_creation_location<'a>(
    context: &'a (impl BaseParseContext + ?Sized),
    name: &FullName,
) -> Option<&'a SourcePathWithSpan> {
    let definition = if let Some(array) = context.array_type_by_catalog_name(name) {
        match array {
            TypeReference::Bound(bound) => context.type_definition_impl(bound.id())?,
            _ => context.get_type_impl(array.full_name()?)?,
        }
    } else {
        context.get_type_impl(name)?
    };
    definition.creation_location(|id| {
        context
            .get_table_by_id(id)
            .map(|(_, table)| table.get_source_path_with_span())
    })
}
