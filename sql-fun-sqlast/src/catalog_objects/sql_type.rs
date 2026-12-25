//! Installed SQL type declarations.
use crate::{
    context::{ParseContext, TypeId},
    names::{ColumnName, FullName, TableName},
    sem::{
        ArrayTypeDefinition, BaseTypeOptions, BuiltinTypeDefinition, ColumnCollection,
        CreateCompositeType, CreateDomain, CreateEnum, ObjectPrivilegeDeclaration,
        OwnerSpecification, PhysicalTypeLayout, ShellTypeDefinition, SourcePathWithSpan, TableId,
        TypeCategory, TypeDefinition, TypeKind, TypeReference, TypeStorage,
    },
};
use std::collections::HashSet;
/// One installed type declaration shared by writable and frozen layers.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(test, derive(serde::Serialize), serde(transparent))]
pub struct Type {
    #[cfg_attr(test, serde(skip))]
    id: TypeId,
    definition: TypeDefinition,
}
impl Type {
    pub(crate) fn implicit_shell(
        shell: &TypeDefinition,
        id: Option<TypeId>,
        source: Option<&SourcePathWithSpan>,
        _context: &impl ParseContext,
    ) -> Self {
        let mut definition = shell.clone();
        definition.set_shell_or_base_creation_location(source);
        Self::new(definition, id)
    }

    pub(crate) fn relation_row(row: CreateCompositeType, id: Option<TypeId>) -> Self {
        Self::new(TypeDefinition::CompositeType(row), id)
    }

    pub(crate) fn without_attribute(&self, name: &ColumnName) -> Option<Self> {
        let mut composite = self.as_composite()?.clone();
        composite.remove_attribute(name);
        Some(Self::relation_row(composite, Some(self.id)))
    }

    pub(crate) fn enum_replacement(
        name: &FullName,
        dto: &CreateEnum,
        context: &impl ParseContext,
    ) -> Self {
        Self::new(TypeDefinition::from(dto), context.type_id_impl(name))
    }

    pub(crate) fn new(definition: TypeDefinition, id: Option<TypeId>) -> Self {
        Self {
            id: id.unwrap_or_else(TypeId::allocate),
            definition,
        }
    }
    pub(crate) const fn id(&self) -> TypeId {
        self.id
    }
    pub(crate) fn from_enum(
        name: &FullName,
        dto: &CreateEnum,
        _context: &impl ParseContext,
    ) -> Self {
        Self::new(TypeDefinition::from(&dto.with_name(name)), None)
    }
    pub(crate) fn from_domain(dto: &CreateDomain, _context: &impl ParseContext) -> Self {
        Self::new(TypeDefinition::from(dto), None)
    }
    pub(crate) fn from_composite(dto: &CreateCompositeType, _context: &impl ParseContext) -> Self {
        Self::new(TypeDefinition::from(dto), None)
    }
    pub(crate) fn from_table(name: &TableName, id: TableId, _context: &impl ParseContext) -> Self {
        Self::new(TypeDefinition::table_ref(name, id), None)
    }
    pub(crate) fn from_base(
        name: &FullName,
        dto: &TypeDefinition,
        context: &impl ParseContext,
    ) -> Self {
        Self::new(dto.clone(), context.type_id_impl(name))
    }
    /// Returns the SQL type kind.
    #[must_use]
    pub const fn kind(&self) -> TypeKind {
        self.definition.kind()
    }
    /// Borrows the array component when present.
    #[must_use]
    pub const fn as_array(&self) -> Option<&ArrayTypeDefinition> {
        self.definition.as_array()
    }
    /// Borrows the enum component when present.
    #[must_use]
    pub const fn as_enum(&self) -> Option<&CreateEnum> {
        self.definition.as_enum()
    }
    /// Borrows the composite component when present.
    #[must_use]
    pub const fn as_composite(&self) -> Option<&CreateCompositeType> {
        self.definition.as_composite()
    }
    /// Borrows the domain component when present.
    #[must_use]
    pub const fn as_domain(&self) -> Option<&CreateDomain> {
        self.definition.as_domain()
    }
    /// Borrows the builtin component when present.
    #[must_use]
    pub const fn as_builtin(&self) -> Option<&BuiltinTypeDefinition> {
        self.definition.as_builtin()
    }
    /// Borrows the shell component when present.
    #[must_use]
    pub const fn as_shell(&self) -> Option<&ShellTypeDefinition> {
        self.definition.as_shell()
    }
    /// Borrows the base component when present.
    #[must_use]
    pub const fn as_base(&self) -> Option<&BuiltinTypeDefinition> {
        self.definition.as_base()
    }
    /// Returns the table identity for a table row type.
    #[must_use]
    pub const fn as_table_ref(&self) -> Option<&TableId> {
        self.definition.as_table_ref()
    }
    /// Borrows the implicit composite component when present.
    #[must_use]
    pub const fn as_implicit_composite(&self) -> Option<&ColumnCollection> {
        self.definition.as_implicit_composite()
    }
    /// Replaces storage settings while retaining the declaration identity.
    #[must_use]
    pub fn with_storage(mut self, storage: Option<TypeStorage>) -> Self {
        self.definition = self.definition.with_storage(storage);
        self
    }
    pub(crate) fn creation_location<'a>(
        &'a self,
        table_location: impl FnOnce(TableId) -> Option<&'a SourcePathWithSpan>,
    ) -> Option<&'a SourcePathWithSpan> {
        self.definition.creation_location(table_location)
    }
    /// Delegates to [`TypeDefinition::applied_alter_locations`].
    #[must_use]
    pub fn applied_alter_locations(&self) -> &[SourcePathWithSpan] {
        self.definition.applied_alter_locations()
    }
    pub(crate) fn extend_applied_alter_locations(&mut self, locations: &[SourcePathWithSpan]) {
        self.definition.extend_applied_alter_locations(locations)
    }
    pub(crate) fn has_enum_label(&self, label: &str) -> bool {
        self.definition.has_enum_label(label)
    }
    /// Delegates to [`TypeDefinition::category`].
    #[must_use]
    pub fn category(&self, context: &impl ParseContext) -> Option<TypeCategory> {
        self.definition.category(context)
    }
    pub(crate) fn intrinsic_category(&self) -> Option<TypeCategory> {
        self.definition.intrinsic_category()
    }
    pub(crate) fn collation_capability_in(
        &self,
        context: &impl ParseContext,
        visited: &mut HashSet<FullName>,
    ) -> Option<bool> {
        self.definition.collation_capability_in(context, visited)
    }
    /// Structural array element, if present.
    #[must_use]
    pub const fn array_element(&self) -> Option<&TypeReference> {
        self.definition.array_element()
    }
    /// Delegates to [`TypeDefinition::physical_layout`].
    #[must_use]
    pub const fn physical_layout(&self) -> Option<PhysicalTypeLayout> {
        self.definition.physical_layout()
    }
    /// Delegates to [`TypeDefinition::base_type_options`].
    #[must_use]
    pub fn base_type_options(&self) -> Option<&BaseTypeOptions> {
        self.definition.base_type_options()
    }
    pub(crate) fn assign_base_type_support_function(&mut self, role: &str, name: &FullName) {
        self.definition
            .assign_base_type_support_function(role, name)
    }
    pub(crate) fn remove_base_type_support_function(&mut self, role: &str) {
        self.definition.remove_base_type_support_function(role)
    }
    pub(crate) const fn alterable_base(&self) -> Option<bool> {
        self.definition.alterable_base()
    }
    /// Delegates to [`TypeDefinition::storage`].
    #[must_use]
    pub const fn storage(&self) -> Option<TypeStorage> {
        self.definition.storage()
    }
    pub(crate) const fn set_storage(&mut self, storage: Option<TypeStorage>) {
        self.definition.set_storage(storage)
    }
    /// Whether this declaration awaits completion.
    #[must_use]
    pub const fn is_shell(&self) -> bool {
        self.definition.is_shell()
    }
    pub(crate) fn has_postgres_array_type(&self) -> bool {
        self.definition.has_postgres_array_type()
    }
    pub(crate) const fn is_builtin(&self) -> bool {
        self.definition.is_builtin()
    }
    pub(crate) const fn is_relation_type(&self) -> bool {
        self.definition.is_relation_type()
    }
    pub(crate) const fn is_domain(&self) -> bool {
        self.definition.is_domain()
    }
    /// Delegates to [`TypeDefinition::owner`].
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.definition.owner()
    }
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) -> bool {
        self.definition.change_owner(owner)
    }
    pub(crate) const fn domain_base(&self) -> Option<&TypeReference> {
        self.definition.domain_base()
    }
    pub(crate) const fn has_structural_ordering(&self) -> bool {
        self.definition.has_structural_ordering()
    }
    /// Delegates to [`TypeDefinition::is_array`].
    #[must_use]
    pub fn is_array(&self) -> Option<bool> {
        self.definition.is_array()
    }
    /// Delegates to [`TypeDefinition::type_reference`].
    #[must_use]
    pub const fn type_reference(&self) -> Option<&TypeReference> {
        self.definition.type_reference()
    }
    /// Delegates to [`TypeDefinition::full_name`].
    #[must_use]
    pub fn full_name(&self) -> Option<&FullName> {
        self.definition.full_name()
    }
    /// Delegates to [`TypeDefinition::is_composite_type`].
    #[must_use]
    pub const fn is_composite_type(&self) -> bool {
        self.definition.is_composite_type()
    }
    pub(crate) fn typed_table_columns(&self) -> Option<ColumnCollection> {
        self.definition.typed_table_columns()
    }
    /// Delegates to [`TypeDefinition::get_composite_type_columns`].
    #[must_use]
    pub fn get_composite_type_columns(&self) -> ColumnCollection {
        self.definition.get_composite_type_columns()
    }
    pub(crate) fn row_table_name(&self, context: &impl ParseContext) -> Option<TableName> {
        self.definition.row_table_name(context)
    }
    pub(crate) fn row_columns(&self, context: &impl ParseContext) -> Option<ColumnCollection> {
        self.definition.row_columns(context)
    }
    /// Delegates to [`TypeDefinition::privilege_declarations`].
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        self.definition.privilege_declarations()
    }
    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) -> bool {
        self.definition.append_privilege(declaration)
    }
    #[cfg(test)]
    pub(crate) fn get_member_type(
        &self,
        context: &impl ParseContext,
        member: &str,
    ) -> Option<TypeReference> {
        self.definition.get_member_type(context, member)
    }
    pub(crate) fn matches_structure(
        &self,
        other: &TypeDefinition,
        context: &impl ParseContext,
    ) -> bool {
        self.definition.matches_structure(other, context)
    }
}

impl std::fmt::Display for Type {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.definition.fmt(f)
    }
}
