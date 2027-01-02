//! Installed SQL type declarations.
use crate::{
    ast::Dialect,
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
    data: TypeData,
}
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(test, derive(serde::Serialize))]
enum TypeData {
    /// An array whose element retains its structural type identity.
    Array(ArrayTypeDefinition),
    /// an enum type
    Enum(CreateEnum),
    /// a composite type
    CompositeType(CreateCompositeType),
    /// a domain type
    Domain(CreateDomain),
    /// a builtin type
    Builtin(BuiltinTypeDefinition),
    /// A declared PostgreSQL type awaiting its full definition.
    Shell(ShellTypeDefinition),
    /// A PostgreSQL base type defined by schema DDL.
    Base(BuiltinTypeDefinition),
    /// In-memory table row definition.
    #[cfg_attr(test, serde(skip))]
    TableRef(TableId, TypeReference),
    /// implicit composite type
    ImplicitComposite(ColumnCollection),
}

impl Type {
    pub(crate) fn implicit_shell(
        shell: &TypeDefinition,
        id: Option<TypeId>,
        source: Option<&SourcePathWithSpan>,
        _context: &impl ParseContext,
    ) -> Self {
        let mut installed = Self::new(shell, id);
        match &mut installed.data {
            TypeData::Shell(definition) => definition.set_creation_location(source),
            TypeData::Base(definition) => definition.set_creation_location(source),
            _ => unreachable!("expected a shell or base type"),
        }
        installed
    }

    pub(crate) fn relation_row(row: CreateCompositeType, id: Option<TypeId>) -> Self {
        Self::from_data(TypeData::CompositeType(row), id)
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
        Self::from_data(TypeData::Enum(dto.clone()), context.type_id_impl(name))
    }

    pub(crate) fn new(definition: &TypeDefinition, id: Option<TypeId>) -> Self {
        let data = match definition {
            TypeDefinition::Array(value) => TypeData::Array(value.clone()),
            TypeDefinition::Enum(value) => TypeData::Enum(value.clone()),
            TypeDefinition::CompositeType(value) => TypeData::CompositeType(value.clone()),
            TypeDefinition::Domain(value) => TypeData::Domain(value.clone()),
            TypeDefinition::Builtin(value) => TypeData::Builtin(value.clone()),
            TypeDefinition::Shell(value) => TypeData::Shell(value.clone()),
            TypeDefinition::Base(value) => TypeData::Base(value.clone()),
            TypeDefinition::TableRef(id, reference) => TypeData::TableRef(*id, reference.clone()),
            TypeDefinition::ImplicitComposite(value) => TypeData::ImplicitComposite(value.clone()),
        };
        Self::from_data(data, id)
    }
    fn from_data(data: TypeData, id: Option<TypeId>) -> Self {
        Self {
            id: id.unwrap_or_else(TypeId::allocate),
            data,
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
        Self::from_data(TypeData::Enum(dto.with_name(name)), None)
    }
    pub(crate) fn from_domain(dto: &CreateDomain, _context: &impl ParseContext) -> Self {
        Self::from_data(TypeData::Domain(dto.clone()), None)
    }
    pub(crate) fn from_composite(dto: &CreateCompositeType, _context: &impl ParseContext) -> Self {
        Self::from_data(TypeData::CompositeType(dto.clone()), None)
    }
    pub(crate) fn from_table(name: &TableName, id: TableId, _context: &impl ParseContext) -> Self {
        Self::new(&TypeDefinition::table_ref(name, id), None)
    }
    pub(crate) fn from_base(
        name: &FullName,
        dto: &TypeDefinition,
        context: &impl ParseContext,
    ) -> Self {
        let mut installed = Self::new(dto, context.type_id_impl(name));
        match &mut installed.data {
            TypeData::Shell(definition) => {
                definition.set_creation_location(context.get_source_path_with_span())
            }
            TypeData::Base(definition) => {
                definition.set_creation_location(context.get_source_path_with_span())
            }
            _ => return installed,
        }
        if !installed.is_shell()
            && let Some(shell) = context.get_type_impl(name).filter(|ty| ty.is_shell())
        {
            installed.extend_applied_alter_locations(shell.applied_alter_locations());
        }
        installed
    }
    /// Returns the SQL type kind.
    #[must_use]
    pub const fn kind(&self) -> TypeKind {
        match &self.data {
            TypeData::Array(..) => TypeKind::Array,
            TypeData::Enum(..) => TypeKind::Enum,
            TypeData::CompositeType(..) => TypeKind::Composite,
            TypeData::Domain(..) => TypeKind::Domain,
            TypeData::Builtin(..) => TypeKind::Builtin,
            TypeData::Shell(..) => TypeKind::Shell,
            TypeData::Base(..) => TypeKind::Base,
            TypeData::TableRef(..) => TypeKind::TableRef,
            TypeData::ImplicitComposite(..) => TypeKind::ImplicitComposite,
        }
    }
    /// Borrows the array component when present.
    #[must_use]
    pub const fn as_array(&self) -> Option<&ArrayTypeDefinition> {
        if let TypeData::Array(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the enum component when present.
    #[must_use]
    pub const fn as_enum(&self) -> Option<&CreateEnum> {
        if let TypeData::Enum(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the composite component when present.
    #[must_use]
    pub const fn as_composite(&self) -> Option<&CreateCompositeType> {
        if let TypeData::CompositeType(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the domain component when present.
    #[must_use]
    pub const fn as_domain(&self) -> Option<&CreateDomain> {
        if let TypeData::Domain(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the builtin component when present.
    #[must_use]
    pub const fn as_builtin(&self) -> Option<&BuiltinTypeDefinition> {
        if let TypeData::Builtin(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the shell component when present.
    #[must_use]
    pub const fn as_shell(&self) -> Option<&ShellTypeDefinition> {
        if let TypeData::Shell(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the base component when present.
    #[must_use]
    pub const fn as_base(&self) -> Option<&BuiltinTypeDefinition> {
        if let TypeData::Base(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Returns the table identity for a table row type.
    #[must_use]
    pub const fn as_table_ref(&self) -> Option<&TableId> {
        if let TypeData::TableRef(value, _) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the implicit composite component when present.
    #[must_use]
    pub const fn as_implicit_composite(&self) -> Option<&ColumnCollection> {
        if let TypeData::ImplicitComposite(value) = &self.data {
            Some(value)
        } else {
            None
        }
    }
    /// Replaces storage settings while retaining the declaration identity.
    #[must_use]
    pub const fn with_storage(mut self, storage: Option<TypeStorage>) -> Self {
        self.set_storage(storage);
        self
    }
    pub(crate) fn creation_location<'a>(
        &'a self,
        table_location: impl FnOnce(TableId) -> Option<&'a SourcePathWithSpan>,
    ) -> Option<&'a SourcePathWithSpan> {
        match &self.data {
            TypeData::Enum(definition) => definition.creation_location(),
            TypeData::CompositeType(definition) => definition.creation_location(),
            TypeData::Domain(definition) => definition.creation_location(),
            TypeData::Shell(definition) => definition.creation_location(),
            TypeData::Base(definition) => definition.creation_location(),
            TypeData::TableRef(id, _) => table_location(*id),
            TypeData::Array(_) | TypeData::Builtin(_) | TypeData::ImplicitComposite(_) => None,
        }
    }
    /// Source locations of applied ALTER statements, in application order.
    #[must_use]
    pub fn applied_alter_locations(&self) -> &[SourcePathWithSpan] {
        match &self.data {
            TypeData::Enum(definition) => definition.applied_alter_locations(),
            TypeData::CompositeType(definition) => definition.applied_alter_locations(),
            TypeData::Domain(definition) => definition.applied_alter_locations(),
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.applied_alter_locations()
            }
            TypeData::Shell(definition) => definition.applied_alter_locations(),
            _ => &[],
        }
    }
    pub(crate) fn extend_applied_alter_locations(&mut self, locations: &[SourcePathWithSpan]) {
        match &mut self.data {
            TypeData::Enum(definition) => definition.extend_applied_alter_locations(locations),
            TypeData::CompositeType(definition) => {
                definition.extend_applied_alter_locations(locations)
            }
            TypeData::Domain(definition) => definition.extend_applied_alter_locations(locations),
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.extend_applied_alter_locations(locations);
            }
            TypeData::Shell(definition) => {
                definition.extend_applied_alter_locations(locations);
            }
            _ => {}
        }
    }
    pub(crate) fn has_enum_label(&self, label: &str) -> bool {
        if let TypeData::Enum(definition) = &self.data {
            definition.has_label(label)
        } else {
            false
        }
    }
    /// See [`TypeDefinition::category`].
    #[must_use]
    pub fn category(&self, context: &impl ParseContext) -> Option<TypeCategory> {
        if Dialect::from(context.metadata()) != Dialect::postgres() {
            return None;
        }
        self.intrinsic_category()
    }
}

#[cfg(test)]
mod category_tests {
    use crate::{names::FullName, sem::TypeDefinition, test_helpers::TestParseContext};

    #[test]
    fn category_follows_selected_definition_and_search_path() {
        use crate::{names::SchemaName, sem::TypeCategory};

        let mut context = TestParseContext::default();
        context
            .set_get_search_path_result(&[SchemaName::from("second"), SchemaName::from("first")]);
        for (schema, code) in [("first", 'q'), ("second", '!')] {
            let name = FullName::with_schema(schema, "custom");
            context.set_get_type_impl_result(
                &name,
                &TypeDefinition::builtin_with_category(
                    &name,
                    Some(TypeCategory::try_from(code).unwrap()),
                    None,
                ),
            );
        }
        let selected = context
            .as_catalog()
            .get_type(&FullName::from_local_name("custom"))
            .unwrap();
        assert_eq!(selected.category(&context).unwrap().code(), '!');
        let qualified = context
            .as_catalog()
            .get_type(&FullName::with_schema("first", "custom"))
            .unwrap();
        assert_eq!(qualified.category(&context).unwrap().code(), 'q');
    }
}

impl Type {
    pub(crate) fn intrinsic_category(&self) -> Option<TypeCategory> {
        match &self.data {
            TypeData::Array(_) => TypeCategory::try_from('A').ok(),
            TypeData::Builtin(definition) | TypeData::Base(definition) => definition.category(),
            TypeData::Shell(_) => None,
            TypeData::Enum(_) => TypeCategory::try_from('E').ok(),
            TypeData::CompositeType(_)
            | TypeData::TableRef(_, _)
            | TypeData::ImplicitComposite(_) => TypeCategory::try_from('C').ok(),
            TypeData::Domain(definition) => definition.category(),
        }
    }
    pub(crate) fn collation_capability_in(
        &self,
        context: &impl ParseContext,
        visited: &mut HashSet<FullName>,
    ) -> Option<bool> {
        match &self.data {
            TypeData::Builtin(definition) | TypeData::Base(definition) => definition.collatable(),
            TypeData::Shell(_) => None,
            TypeData::Array(array) => array.element().collation_capability_in(context, visited),
            TypeData::Domain(domain) => domain
                .base_type()?
                .collation_capability_in(context, visited),
            TypeData::Enum(_)
            | TypeData::CompositeType(_)
            | TypeData::TableRef(_, _)
            | TypeData::ImplicitComposite(_) => Some(false),
        }
    }
    /// Structural array element, if present.
    #[must_use]
    pub const fn array_element(&self) -> Option<&TypeReference> {
        if let TypeData::Array(array) = &self.data {
            Some(array.element())
        } else {
            None
        }
    }
    /// See [`TypeDefinition::physical_layout`].
    #[must_use]
    pub const fn physical_layout(&self) -> Option<PhysicalTypeLayout> {
        match &self.data {
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.physical_layout()
            }
            _ => None,
        }
    }
    /// See [`TypeDefinition::base_type_options`].
    #[must_use]
    pub fn base_type_options(&self) -> Option<&BaseTypeOptions> {
        match &self.data {
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.base_type_options()
            }
            _ => None,
        }
    }
    fn base_type_options_mut(&mut self) -> &mut BaseTypeOptions {
        match &mut self.data {
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.base_type_options_mut()
            }
            _ => unreachable!("base type settings require a base definition"),
        }
    }
    pub(crate) fn assign_base_type_support_function(&mut self, role: &str, name: &FullName) {
        self.base_type_options_mut()
            .assign_support_function(role, name);
    }
    pub(crate) fn remove_base_type_support_function(&mut self, role: &str) {
        self.base_type_options_mut().remove_support_function(role);
    }
    pub(crate) const fn alterable_base(&self) -> Option<bool> {
        match &self.data {
            TypeData::Base(_) => Some(true),
            TypeData::Builtin(definition) => definition.alterable_base(),
            _ => Some(false),
        }
    }
    /// See [`TypeDefinition::storage`].
    #[must_use]
    pub const fn storage(&self) -> Option<TypeStorage> {
        match &self.data {
            TypeData::Builtin(definition) | TypeData::Base(definition) => definition.storage(),
            _ => None,
        }
    }
    pub(crate) const fn set_storage(&mut self, storage: Option<TypeStorage>) {
        if let TypeData::Builtin(definition) | TypeData::Base(definition) = &mut self.data {
            definition.set_storage(storage);
        }
    }
    /// Whether this declaration awaits completion.
    #[must_use]
    pub const fn is_shell(&self) -> bool {
        matches!(&self.data, TypeData::Shell(_))
    }
    pub(crate) fn has_postgres_array_type(&self) -> bool {
        match &self.data {
            TypeData::Shell(_) => false,
            TypeData::Builtin(definition) => {
                let Some(name) = definition.reference().full_name() else {
                    return false;
                };
                if name
                    .schema()
                    .is_none_or(|schema| schema.as_str() != "pg_catalog")
                {
                    return true;
                }
                // The builtin inventory omits ordinary generated arrays. The
                // PostgreSQL 15–18 catalogs have these exceptions by category.
                match definition.category().map(TypeCategory::code) {
                    Some('P') => matches!(name.name().as_str(), "cstring" | "record"),
                    Some('Z') => name.name().as_str() == "char",
                    Some('X') => false,
                    _ => true,
                }
            }
            _ => true,
        }
    }
    pub(crate) const fn is_builtin(&self) -> bool {
        matches!(&self.data, TypeData::Builtin(_))
    }
    pub(crate) const fn is_relation_type(&self) -> bool {
        matches!(&self.data, TypeData::TableRef(_, _))
    }
    pub(crate) const fn is_domain(&self) -> bool {
        matches!(&self.data, TypeData::Domain(_))
    }
    /// Ownership retained by a standalone type definition.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        match &self.data {
            TypeData::Enum(definition) => definition.owner(),
            TypeData::CompositeType(definition) => definition.owner(),
            TypeData::Domain(definition) => definition.owner(),
            _ => None,
        }
    }
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) -> bool {
        match &mut self.data {
            TypeData::Enum(definition) => definition.change_owner(owner),
            TypeData::CompositeType(definition) => definition.change_owner(owner),
            TypeData::Domain(definition) => definition.change_owner(owner),
            _ => return false,
        }
        true
    }
    pub(crate) const fn domain_base(&self) -> Option<&TypeReference> {
        if let TypeData::Domain(domain) = &self.data {
            domain.base_type()
        } else {
            None
        }
    }
    pub(crate) const fn has_structural_ordering(&self) -> bool {
        matches!(
            &self.data,
            TypeData::Enum(_)
                | TypeData::CompositeType(_)
                | TypeData::TableRef(..)
                | TypeData::ImplicitComposite(_)
        )
    }
    /// See [`TypeDefinition::is_array`].
    #[must_use]
    pub fn is_array(&self) -> Option<bool> {
        match &self.data {
            TypeData::Array(_) => Some(true),
            TypeData::Enum(_) | TypeData::Shell(_) => Some(false),
            TypeData::CompositeType(_) => Some(false),
            TypeData::Domain(create_domain) => create_domain.type_ref().is_array(),
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.reference().is_array()
            }
            TypeData::TableRef(_, type_reference) => type_reference.is_array(),
            TypeData::ImplicitComposite(_) => Some(false),
        }
    }
    /// See [`TypeDefinition::type_reference`].
    #[must_use]
    pub const fn type_reference(&self) -> Option<&TypeReference> {
        match &self.data {
            TypeData::Array(_) => None,
            TypeData::Enum(definition) => Some(definition.type_ref()),
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                Some(definition.reference())
            }
            TypeData::Domain(ct) => Some(ct.type_ref()),
            TypeData::CompositeType(ct) => ct.type_ref().as_ref(),
            TypeData::TableRef(_, tr) => Some(tr),
            TypeData::Shell(shell) => Some(shell.reference()),
            TypeData::ImplicitComposite(_) => None,
        }
    }
    /// See [`TypeDefinition::full_name`].
    #[must_use]
    pub fn full_name(&self) -> Option<&FullName> {
        match &self.data {
            TypeData::Array(_) => None,
            TypeData::Enum(create_enum) => Some(create_enum.name()),
            TypeData::CompositeType(create_composite_type) => create_composite_type.name(),
            TypeData::Domain(create_domain) => Some(create_domain.name()),
            TypeData::Builtin(definition) | TypeData::Base(definition) => {
                definition.reference().full_name()
            }
            TypeData::TableRef(_, reference) => reference.full_name(),
            TypeData::Shell(shell) => shell.reference().full_name(),
            TypeData::ImplicitComposite(_) => None,
        }
    }
    /// See [`TypeDefinition::is_composite_type`].
    #[must_use]
    pub const fn is_composite_type(&self) -> bool {
        matches!(&self.data, TypeData::CompositeType(_))
    }
    pub(crate) fn typed_table_columns(&self) -> Option<ColumnCollection> {
        match &self.data {
            TypeData::CompositeType(composite) => Some(composite.typed_table_columns()),
            _ => None,
        }
    }
    /// See [`TypeDefinition::get_composite_type_columns`].
    #[must_use]
    pub fn get_composite_type_columns(&self) -> ColumnCollection {
        match &self.data {
            TypeData::CompositeType(ct) => ct.get_column_collection(),
            _ => unreachable!(),
        }
    }
    pub(crate) fn row_table_name(&self, context: &impl ParseContext) -> Option<TableName> {
        match &self.data {
            TypeData::TableRef(id, _) => {
                Some(TableName::from(context.get_table_by_id(*id)?.0.clone()))
            }
            TypeData::Domain(domain) => domain.row_table_name(context),
            _ => None,
        }
    }
    pub(crate) fn row_columns(&self, context: &impl ParseContext) -> Option<ColumnCollection> {
        match &self.data {
            TypeData::TableRef(id, _) => {
                Some(context.get_table_by_id(*id)?.1.function_row_columns())
            }
            TypeData::Domain(domain) => domain.base_type()?.row_columns(context),
            TypeData::CompositeType(composite) => Some(composite.get_column_collection()),
            TypeData::ImplicitComposite(columns) => Some(columns.clone()),
            _ => None,
        }
    }
    /// Recorded privilege declarations on the nominal type.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        match &self.data {
            TypeData::Builtin(value) | TypeData::Base(value) => value.privilege_declarations(),
            TypeData::Domain(value) => value.privilege_declarations(),
            TypeData::CompositeType(value) => value.privilege_declarations(),
            TypeData::Enum(value) => value.privilege_declarations(),
            _ => &[],
        }
    }
    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) -> bool {
        match &mut self.data {
            TypeData::Builtin(value) | TypeData::Base(value) => value.append_privilege(declaration),
            TypeData::Domain(value) => value.append_privilege(declaration),
            TypeData::CompositeType(value) => value.append_privilege(declaration),
            TypeData::Enum(value) => value.append_privilege(declaration),
            _ => return false,
        }
        true
    }
    #[cfg(test)]
    pub(crate) fn get_member_type(
        &self,
        context: &impl ParseContext,
        member: &str,
    ) -> Option<TypeReference> {
        self.row_columns(context)?
            .get_column_def(&ColumnName::from(member))?
            .get_type_cloned()
    }
    pub(crate) fn matches_structure(
        &self,
        other: &TypeDefinition,
        context: &impl ParseContext,
    ) -> bool {
        let equal = match (&self.data, other) {
            (TypeData::Array(a), TypeDefinition::Array(b)) => a == b,
            (TypeData::Enum(a), TypeDefinition::Enum(b)) => a == b,
            (TypeData::CompositeType(a), TypeDefinition::CompositeType(b)) => a == b,
            (TypeData::Domain(a), TypeDefinition::Domain(b)) => a == b,
            (TypeData::Builtin(a), TypeDefinition::Builtin(b)) => a == b,
            (TypeData::Shell(a), TypeDefinition::Shell(b)) => a == b,
            (TypeData::Base(a), TypeDefinition::Base(b)) => a == b,
            (TypeData::ImplicitComposite(a), TypeDefinition::ImplicitComposite(b)) => a == b,
            (TypeData::TableRef(a, b), TypeDefinition::TableRef(c, d)) => a == c && b == d,
            _ => false,
        };
        if equal {
            return true;
        }
        let left = match &self.data {
            TypeData::CompositeType(value) => value.anonymous_columns(),
            TypeData::ImplicitComposite(value) => Some(value.clone()),
            _ => None,
        };
        match (left, other.structural_columns()) {
            (Some(left), Some(right)) => {
                left.matches_type_structure_with(&right, |a, b| a.matches_structure(b, context))
            }
            _ => false,
        }
    }
}

impl std::fmt::Display for Type {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.data {
            TypeData::Array(array) => write!(f, "{}[]", array.element()),
            TypeData::ImplicitComposite(columns) => columns.fmt_type_shape(f),
            TypeData::CompositeType(composite) if composite.name().is_none() => {
                composite.get_column_collection().fmt_type_shape(f)
            }
            _ => match self.type_reference() {
                Some(reference) => write!(f, "{reference}"),
                None => f.write_str("unnamed SQL type"),
            },
        }
    }
}
