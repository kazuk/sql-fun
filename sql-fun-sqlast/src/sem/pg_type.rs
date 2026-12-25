mod array;
mod category;
mod concrete_type;
mod dynamic_type;
mod type_ref;

pub use self::{
    array::ArrayTypeDefinition,
    category::TypeCategory,
    type_ref::{BoundTypeReference, TypeReference},
};

use crate::ast::Dialect;

use crate::{
    context::{BaseParseContext, ParseContext},
    names::{ColumnName, FullName, LocalName, SchemaName, TableName},
    sem::{
        ColumnCollection, CreateCompositeType, CreateDomain, CreateEnum,
        ObjectPrivilegeDeclaration, OwnerSpecification, SourcePathWithSpan, TableId,
    },
};
use std::collections::{BTreeMap, HashSet};

/// type definitions
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TypeDefinition {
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
    #[serde(skip)]
    TableRef(TableId, TypeReference),
    /// implicit composite type
    ImplicitComposite(ColumnCollection),
}

/// Classification of a SQL type, independent of its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeKind {
    /// Array type.
    Array,
    /// Enum type.
    Enum,
    /// Composite type.
    Composite,
    /// Domain type.
    Domain,
    /// Builtin type.
    Builtin,
    /// Shell type.
    Shell,
    /// Base type.
    Base,
    /// Row type of a table.
    TableRef,
    /// Implicit composite type.
    ImplicitComposite,
}
impl TypeDefinition {
    /// Returns the SQL type kind.
    #[must_use]
    pub const fn kind(&self) -> TypeKind {
        match self {
            Self::Array(..) => TypeKind::Array,
            Self::Enum(..) => TypeKind::Enum,
            Self::CompositeType(..) => TypeKind::Composite,
            Self::Domain(..) => TypeKind::Domain,
            Self::Builtin(..) => TypeKind::Builtin,
            Self::Shell(..) => TypeKind::Shell,
            Self::Base(..) => TypeKind::Base,
            Self::TableRef(..) => TypeKind::TableRef,
            Self::ImplicitComposite(..) => TypeKind::ImplicitComposite,
        }
    }
    /// Borrows the array component when present.
    #[must_use]
    pub const fn as_array(&self) -> Option<&ArrayTypeDefinition> {
        if let Self::Array(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the enum component when present.
    #[must_use]
    pub const fn as_enum(&self) -> Option<&CreateEnum> {
        if let Self::Enum(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the composite component when present.
    #[must_use]
    pub const fn as_composite(&self) -> Option<&CreateCompositeType> {
        if let Self::CompositeType(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the domain component when present.
    #[must_use]
    pub const fn as_domain(&self) -> Option<&CreateDomain> {
        if let Self::Domain(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the builtin component when present.
    #[must_use]
    pub const fn as_builtin(&self) -> Option<&BuiltinTypeDefinition> {
        if let Self::Builtin(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the shell component when present.
    #[must_use]
    pub const fn as_shell(&self) -> Option<&ShellTypeDefinition> {
        if let Self::Shell(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the base component when present.
    #[must_use]
    pub const fn as_base(&self) -> Option<&BuiltinTypeDefinition> {
        if let Self::Base(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Returns the table identity for a table row type.
    #[must_use]
    pub const fn as_table_ref(&self) -> Option<&TableId> {
        if let Self::TableRef(value, _) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Borrows the implicit composite component when present.
    #[must_use]
    pub const fn as_implicit_composite(&self) -> Option<&ColumnCollection> {
        if let Self::ImplicitComposite(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

/// A shell type's nominal reference and in-memory provenance.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct ShellTypeDefinition {
    reference: TypeReference,
    #[serde(skip)]
    applied_alter_locations: Vec<SourcePathWithSpan>,
    #[serde(skip)]
    creation_location: Option<SourcePathWithSpan>,
}

impl PartialEq for ShellTypeDefinition {
    fn eq(&self, other: &Self) -> bool {
        self.reference == other.reference
    }
}

impl Eq for ShellTypeDefinition {}

impl std::hash::Hash for ShellTypeDefinition {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.reference.hash(state);
    }
}

/// PostgreSQL physical layout facts, which can be known independently.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PhysicalTypeLayout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    length: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alignment: Option<char>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by_value: Option<bool>,
}

/// PostgreSQL storage strategy for values of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TypeStorage {
    /// Store the value inline without compression.
    #[serde(rename = "p")]
    Plain,
    /// Allow out-of-line storage without compression.
    #[serde(rename = "e")]
    External,
    /// Allow compression and out-of-line storage.
    #[serde(rename = "x")]
    Extended,
    /// Prefer inline storage and allow compression.
    #[serde(rename = "m")]
    Main,
}

impl TypeStorage {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "plain" => Some(Self::Plain),
            "external" => Some(Self::External),
            "extended" => Some(Self::Extended),
            "main" => Some(Self::Main),
            _ => None,
        }
    }
}

impl PhysicalTypeLayout {
    /// PostgreSQL internal length, including negative codes for variable-length types.
    #[must_use]
    pub const fn length(self) -> Option<i16> {
        self.length
    }

    /// PostgreSQL alignment code.
    #[must_use]
    pub const fn alignment(self) -> Option<char> {
        self.alignment
    }

    /// Whether values are passed by value.
    #[must_use]
    pub const fn by_value(self) -> Option<bool> {
        self.by_value
    }

    pub(crate) fn is_varlena(self) -> Option<bool> {
        self.length.map(|length| length == -1)
    }

    pub(crate) const fn new(length: i16, alignment: char, by_value: bool) -> Self {
        Self::from_parts(Some(length), Some(alignment), Some(by_value))
    }

    pub(crate) const fn from_parts(
        length: Option<i16>,
        alignment: Option<char>,
        by_value: Option<bool>,
    ) -> Self {
        Self {
            length,
            alignment,
            by_value,
        }
    }
}

/// Additional effective PostgreSQL base type options.
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BaseTypeOptions {
    declaration: Option<BaseTypeDeclarationOptions>,
    routines: BTreeMap<String, Option<FullName>>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct BaseTypeDeclarationOptions {
    preferred: bool,
    delimiter: char,
    default_text: Option<String>,
    element: Option<TypeReference>,
}

impl Default for BaseTypeDeclarationOptions {
    fn default() -> Self {
        Self {
            preferred: false,
            delimiter: ',',
            default_text: None,
            element: None,
        }
    }
}

impl BaseTypeOptions {
    pub(super) const REQUIRED_ROLES: [&str; 2] = ["input", "output"];
    const ALTERABLE_ROLES: [&str; 6] = [
        "receive",
        "send",
        "typmod_in",
        "typmod_out",
        "analyze",
        "subscript",
    ];

    pub(super) fn is_routine_role(role: &str) -> bool {
        Self::REQUIRED_ROLES.contains(&role) || Self::is_alterable_routine_role(role)
    }

    pub(super) fn is_alterable_routine_role(role: &str) -> bool {
        Self::ALTERABLE_ROLES.contains(&role)
    }

    pub(super) fn declared() -> Self {
        Self {
            declaration: Some(BaseTypeDeclarationOptions::default()),
            routines: Self::REQUIRED_ROLES
                .into_iter()
                .chain(Self::ALTERABLE_ROLES)
                .map(|role| (role.to_owned(), None))
                .collect(),
        }
    }

    const fn declaration_mut(&mut self) -> &mut BaseTypeDeclarationOptions {
        self.declaration
            .as_mut()
            .expect("options for a declared base type")
    }

    pub(super) const fn set_preferred(&mut self, preferred: bool) {
        self.declaration_mut().preferred = preferred;
    }

    pub(super) fn set_delimiter(&mut self, delimiter: &str) {
        self.declaration_mut().delimiter = char::from(delimiter.bytes().next().unwrap_or(0));
    }

    pub(super) fn set_default_text(&mut self, text: String) {
        self.declaration_mut().default_text = Some(text);
    }

    pub(super) fn set_element(&mut self, element: TypeReference) {
        self.declaration_mut().element = Some(element);
    }

    pub(super) fn assign_support_function(&mut self, role: &str, name: &FullName) {
        self.routines.insert(role.to_owned(), Some(name.clone()));
    }

    fn remove_support_function(&mut self, role: &str) {
        self.routines.insert(role.to_owned(), None);
    }

    fn rename_element_relation(&mut self, old: &TableName, new: &TableName) {
        if let Some(options) = &mut self.declaration
            && let Some(element) = &mut options.element
        {
            element.rename_relation(old, new);
        }
    }

    /// Whether the type is preferred in its category, when known.
    #[must_use]
    pub fn preferred(&self) -> Option<bool> {
        self.declaration.as_ref().map(|options| options.preferred)
    }

    /// The element delimiter, when known.
    #[must_use]
    pub fn delimiter(&self) -> Option<char> {
        self.declaration.as_ref().map(|options| options.delimiter)
    }

    /// The default text. The outer option indicates whether the setting is known.
    #[must_use]
    pub fn default_text(&self) -> Option<Option<&str>> {
        self.declaration
            .as_ref()
            .map(|options| options.default_text.as_deref())
    }

    /// The element type. The outer option indicates whether the setting is known.
    #[must_use]
    pub fn element(&self) -> Option<Option<&TypeReference>> {
        self.declaration
            .as_ref()
            .map(|options| options.element.as_ref())
    }

    /// The opaque name for a normalized role. The outer option indicates whether it is known.
    #[must_use]
    pub fn support_function(&self, role: &str) -> Option<Option<&FullName>> {
        self.routines.get(role).map(Option::as_ref)
    }
}

/// Catalog-loaded nominal type and its optional PostgreSQL facts.
/// The flattened reference retains the existing serialized reference shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BuiltinTypeDefinition {
    #[serde(flatten)]
    reference: TypeReference,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category: Option<TypeCategory>,
    #[serde(deserialize_with = "deserialize_collatable")]
    collatable: Option<bool>,
    #[serde(skip)]
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    #[serde(skip)]
    applied_alter_locations: Vec<SourcePathWithSpan>,
    #[serde(skip)]
    creation_location: Option<SourcePathWithSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    physical_layout: Option<PhysicalTypeLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alterable_base: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    storage: Option<TypeStorage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_type_options: Option<Box<BaseTypeOptions>>,
}

impl BuiltinTypeDefinition {
    fn rename_element_relation(&mut self, old: &TableName, new: &TableName) {
        if let Some(options) = &mut self.base_type_options {
            options.rename_element_relation(old, new);
        }
    }
}

impl BuiltinTypeDefinition {
    /// Whether the catalog records this type as collatable.
    pub const fn collatable(&self) -> Option<bool> {
        self.collatable
    }

    /// Whether the catalog identifies this builtin as an alterable base type.
    pub const fn alterable_base(&self) -> Option<bool> {
        self.alterable_base
    }
}

impl PartialEq for BuiltinTypeDefinition {
    fn eq(&self, other: &Self) -> bool {
        self.reference == other.reference
            && self.category == other.category
            && self.collatable == other.collatable
            && self.physical_layout == other.physical_layout
            && self.alterable_base == other.alterable_base
            && self.storage == other.storage
            && self.base_type_options == other.base_type_options
    }
}
impl Eq for BuiltinTypeDefinition {}
impl std::hash::Hash for BuiltinTypeDefinition {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.reference.hash(state);
        self.category.hash(state);
        self.collatable.hash(state);
        self.physical_layout.hash(state);
        self.alterable_base.hash(state);
        self.storage.hash(state);
        self.base_type_options.hash(state);
    }
}

#[cfg(test)]
mod builtin_type_definition_tests {
    use crate::test_helpers::TestParseContext;

    use crate::{
        names::FullName,
        sem::{TypeReference, pg_type::TypeDefinition},
    };

    #[rstest::rstest]
    fn nullable_fact_survives_serialization(
        #[values(Some(true), Some(false), None)] expected: Option<bool>,
    ) {
        let definition =
            TypeDefinition::builtin(&FullName::with_schema("public", "custom"), expected);
        let context = TestParseContext::default();
        let serialized = serde_json::to_value(&definition).unwrap();
        assert!(serialized["Builtin"].get("collatable").is_some());
        assert_eq!(
            serialized["Builtin"]["collatable"],
            serde_json::to_value(expected).unwrap()
        );
        let restored: TypeDefinition = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored, definition);
        assert_eq!(
            TypeReference::dynamic(&restored).collation_capability(&context),
            expected
        );
    }

    #[test]
    fn semantic_definitions_also_require_the_fact_key() {
        let definition = TypeDefinition::builtin(&FullName::with_schema("public", "custom"), None);
        let mut serialized = serde_json::to_value(definition).unwrap();
        serialized["Builtin"]
            .as_object_mut()
            .unwrap()
            .remove("collatable");
        assert!(serde_json::from_value::<TypeDefinition>(serialized).is_err());
    }

    #[test]
    fn definition_preserves_flattened_reference_shape() {
        let name = FullName::with_schema("pg_catalog", "custom");
        let definition = TypeDefinition::builtin(&name, None);
        let json = serde_json::to_value(&definition).unwrap();
        assert!(json["Builtin"]["Concrete"].is_object());
        assert!(json["Builtin"].get("category").is_none());
        assert_eq!(
            serde_json::from_value::<TypeDefinition>(json).unwrap(),
            definition
        );
    }
}

impl std::fmt::Display for TypeDefinition {
    /// Diagnostic spelling; anonymous structures have no canonical catalog text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Array(array) => write!(f, "{}[]", array.element()),
            Self::ImplicitComposite(columns) => columns.fmt_type_shape(f),
            Self::CompositeType(composite) if composite.name().is_none() => {
                composite.get_column_collection().fmt_type_shape(f)
            }
            _ => {
                if let Some(reference) = self.type_reference() {
                    write!(f, "{reference}")
                } else {
                    f.write_str("unnamed SQL type")
                }
            }
        }
    }
}

// deserialize_with makes presence mandatory while accepting explicit JSON null.
pub(crate) fn deserialize_collatable<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer)
}

impl TypeDefinition {
    pub(crate) fn creation_location<'a>(
        &'a self,
        table_location: impl FnOnce(TableId) -> Option<&'a SourcePathWithSpan>,
    ) -> Option<&'a SourcePathWithSpan> {
        match self {
            Self::Enum(definition) => definition.creation_location(),
            Self::CompositeType(definition) => definition.creation_location(),
            Self::Domain(definition) => definition.creation_location(),
            Self::Shell(definition) => definition.creation_location.as_ref(),
            Self::Base(definition) => definition.creation_location.as_ref(),
            Self::TableRef(id, _) => table_location(*id),
            Self::Array(_) | Self::Builtin(_) | Self::ImplicitComposite(_) => None,
        }
    }

    pub(crate) fn set_shell_or_base_creation_location(
        &mut self,
        source: Option<&SourcePathWithSpan>,
    ) {
        match self {
            Self::Shell(definition) => definition.creation_location = source.cloned(),
            Self::Base(definition) => definition.creation_location = source.cloned(),
            _ => unreachable!("expected a shell or base type"),
        }
    }

    /// Source locations of applied ALTER statements, in catalog application order.
    #[must_use]
    pub fn applied_alter_locations(&self) -> &[SourcePathWithSpan] {
        match self {
            Self::Enum(definition) => definition.applied_alter_locations(),
            Self::CompositeType(definition) => definition.applied_alter_locations(),
            Self::Domain(definition) => definition.applied_alter_locations(),
            Self::Builtin(definition) | Self::Base(definition) => {
                &definition.applied_alter_locations
            }
            Self::Shell(definition) => &definition.applied_alter_locations,
            _ => &[],
        }
    }

    pub(crate) fn extend_applied_alter_locations(&mut self, locations: &[SourcePathWithSpan]) {
        match self {
            Self::Enum(definition) => definition.extend_applied_alter_locations(locations),
            Self::CompositeType(definition) => definition.extend_applied_alter_locations(locations),
            Self::Domain(definition) => definition.extend_applied_alter_locations(locations),
            Self::Builtin(definition) | Self::Base(definition) => {
                definition
                    .applied_alter_locations
                    .extend_from_slice(locations);
            }
            Self::Shell(definition) => {
                definition
                    .applied_alter_locations
                    .extend_from_slice(locations);
            }
            _ => {}
        }
    }

    /// Construct a shell definition from its nominal type reference.
    #[must_use]
    pub const fn shell(reference: TypeReference) -> Self {
        Self::Shell(ShellTypeDefinition {
            reference,
            applied_alter_locations: Vec::new(),
            creation_location: None,
        })
    }

    pub(crate) fn has_enum_label(&self, label: &str) -> bool {
        if let Self::Enum(definition) = self {
            definition.has_label(label)
        } else {
            false
        }
    }

    /// PostgreSQL classification from catalog metadata or verified DDL semantics.
    ///
    /// Missing metadata, unresolved domains, and non-PostgreSQL contexts
    /// return `None`, distinct from the PostgreSQL codes `X` and `U`.
    pub fn category(&self, context: &(impl BaseParseContext + ?Sized)) -> Option<TypeCategory> {
        if Dialect::from(context.metadata()) != Dialect::postgres() {
            return None;
        }
        self.intrinsic_category()
    }
}

#[cfg(test)]
mod category_tests {
    #[cfg(feature = "sqlite")]
    use crate::ast::Dialect;
    #[cfg(feature = "sqlite")]
    use crate::sem::TypeCategory;

    use crate::{
        context::BaseParseContext, names::FullName, sem::pg_type::TypeDefinition,
        test_helpers::TestParseContext,
    };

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
            .get_type(&FullName::from_local_name("custom"))
            .unwrap();
        assert_eq!(selected.category(&context).unwrap().code(), '!');
        let qualified = context
            .get_type(&FullName::with_schema("first", "custom"))
            .unwrap();
        assert_eq!(qualified.category(&context).unwrap().code(), 'q');
    }

    #[test]
    #[cfg(feature = "sqlite")]
    fn postgres_metadata_does_not_classify_sqlite_types() {
        let name = FullName::with_schema("pg_catalog", "int4");
        let category = TypeCategory::try_from('N').unwrap();
        let definition = TypeDefinition::builtin_with_category(&name, Some(category), None);
        let context = TestParseContext::default().with_dialect(Dialect::sqlite());
        assert_eq!(definition.category(&context), None);
    }
}

impl TypeDefinition {
    pub(crate) fn intrinsic_category(&self) -> Option<TypeCategory> {
        match self {
            Self::Array(_) => TypeCategory::try_from('A').ok(),
            Self::Builtin(definition) | Self::Base(definition) => definition.category,
            Self::Shell(_) => None,
            Self::Enum(_) => TypeCategory::try_from('E').ok(),
            Self::CompositeType(_) | Self::TableRef(_, _) | Self::ImplicitComposite(_) => {
                TypeCategory::try_from('C').ok()
            }
            Self::Domain(definition) => definition.category(),
        }
    }
}

impl TypeDefinition {
    pub(crate) fn collation_capability_in(
        &self,
        context: &impl ParseContext,
        visited: &mut HashSet<FullName>,
    ) -> Option<bool> {
        match self {
            Self::Builtin(definition) | Self::Base(definition) => definition.collatable,
            Self::Shell(_) => None,
            Self::Array(array) => array.element().collation_capability_in(context, visited),
            Self::Domain(domain) => domain
                .base_type()?
                .collation_capability_in(context, visited),
            Self::Enum(_)
            | Self::CompositeType(_)
            | Self::TableRef(_, _)
            | Self::ImplicitComposite(_) => Some(false),
        }
    }
}

#[cfg(test)]
mod definition_collation_tests {
    use crate::{
        names::{FullName, TableName},
        sem::{
            ColumnCollection, CompositeFieldCollection, CreateCompositeType, CreateEnum, TableId,
            TypeDefinition, TypeReference,
        },
        test_helpers::TestParseContext,
    };

    #[test]
    fn structural_rows_are_not_collatable() {
        let context = TestParseContext::default();
        let composite = CreateCompositeType::from_fields(&CompositeFieldCollection::default());
        let reference = TypeReference::dynamic(&TypeDefinition::from(&composite));
        assert_eq!(reference.collation_capability(&context), Some(false));
        let row = TypeReference::dynamic(&TypeDefinition::implicit_composite(
            &ColumnCollection::default(),
        ));
        assert_eq!(row.collation_capability(&context), Some(false));
        let enumeration =
            CreateEnum::new(&FullName::with_schema("public", "enum"), &["a".to_owned()]);
        let enumeration = TypeReference::dynamic(&TypeDefinition::from(&enumeration));
        assert_eq!(enumeration.collation_capability(&context), Some(false));
        let table = TableName::from(FullName::with_schema("public", "table"));
        let row = TypeReference::dynamic(&TypeDefinition::table_ref(&table, TableId::allocate()));
        assert_eq!(row.collation_capability(&context), Some(false));
    }
}

impl TypeDefinition {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        match self {
            Self::Array(value) => value.rename_relation(old, new),
            Self::CompositeType(value) => value.rename_relation(old, new),
            Self::Domain(value) => value.rename_relation(old, new),
            Self::TableRef(_, ty) => ty.rename_relation(old, new),
            Self::ImplicitComposite(columns) => columns.rename_relation(old, new),
            Self::Base(definition) | Self::Builtin(definition) => {
                definition.reference.rename_relation(old, new);
                definition.rename_element_relation(old, new);
            }
            Self::Enum(definition) => definition.rename_type_reference(old, new),
            Self::Shell(definition) => definition.reference.rename_relation(old, new),
        }
    }

    pub(crate) fn implicit_composite(columns: &ColumnCollection) -> Self {
        Self::ImplicitComposite(columns.clone())
    }

    /// Define a structural array without requiring a catalog name for its element.
    #[must_use]
    pub fn array(element: &TypeReference) -> Self {
        Self::Array(ArrayTypeDefinition::new(element))
    }

    pub(crate) const fn array_element(&self) -> Option<&TypeReference> {
        if let Self::Array(array) = self {
            Some(array.element())
        } else {
            None
        }
    }

    pub(crate) fn matches_structure(&self, other: &Self, context: &impl ParseContext) -> bool {
        self.matches_structure_with(other, |left, right| left.matches_structure(right, context))
    }

    pub(crate) fn matches_structure_with(
        &self,
        other: &Self,
        matches: impl Fn(&TypeReference, &TypeReference) -> bool,
    ) -> bool {
        if self == other {
            return true;
        }
        // Anonymous record descriptors are positional. A named composite
        // retains nominal identity; equal field layouts do not authorize an
        // implicit conversion from an anonymous record to that named type.
        match (self.structural_columns(), other.structural_columns()) {
            (Some(left), Some(right)) => left.matches_type_structure_with(&right, matches),
            _ => false,
        }
    }

    fn structural_columns(&self) -> Option<ColumnCollection> {
        match self {
            Self::CompositeType(value) if value.type_ref().is_none() => {
                Some(value.get_column_collection())
            }
            Self::ImplicitComposite(value) => Some(value.clone()),
            _ => None,
        }
    }

    pub(crate) fn is_anonymous_record(&self) -> bool {
        self.structural_columns().is_some()
    }

    /// Construct a catalog type with explicit category and collation facts.
    pub fn builtin_with_category(
        full_name: &FullName,
        category: Option<TypeCategory>,
        collatable: Option<bool>,
    ) -> Self {
        Self::Builtin(BuiltinTypeDefinition {
            reference: TypeReference::concrete_type_ref(full_name, false),
            category,
            collatable,
            privilege_declarations: Vec::new(),
            applied_alter_locations: Vec::new(),
            creation_location: None,
            physical_layout: None,
            alterable_base: None,
            storage: None,
            base_type_options: None,
        })
    }

    /// Known PostgreSQL physical layout facts.
    #[must_use]
    pub const fn physical_layout(&self) -> Option<PhysicalTypeLayout> {
        match self {
            Self::Builtin(definition) | Self::Base(definition) => definition.physical_layout,
            _ => None,
        }
    }

    pub(crate) const fn with_physical_layout(mut self, layout: PhysicalTypeLayout) -> Self {
        if let Self::Builtin(definition) | Self::Base(definition) = &mut self {
            definition.physical_layout = Some(layout);
        }
        self
    }

    /// Additional retained PostgreSQL base type options, when available.
    #[must_use]
    pub fn base_type_options(&self) -> Option<&BaseTypeOptions> {
        match self {
            Self::Builtin(definition) | Self::Base(definition) => {
                definition.base_type_options.as_deref()
            }
            _ => None,
        }
    }

    pub(super) fn with_base_type_options(mut self, options: BaseTypeOptions) -> Self {
        *self.base_type_options_mut() = options;
        self
    }

    pub(crate) fn assign_base_type_support_function(&mut self, role: &str, name: &FullName) {
        self.base_type_options_mut()
            .assign_support_function(role, name);
    }

    pub(crate) fn remove_base_type_support_function(&mut self, role: &str) {
        self.base_type_options_mut().remove_support_function(role);
    }

    fn base_type_options_mut(&mut self) -> &mut BaseTypeOptions {
        match self {
            Self::Builtin(definition) | Self::Base(definition) => definition
                .base_type_options
                .get_or_insert_with(Box::default),
            _ => unreachable!("base type settings require a base definition"),
        }
    }

    pub(crate) const fn with_builtin_alterability(mut self, alterable_base: Option<bool>) -> Self {
        if let Self::Builtin(definition) = &mut self {
            definition.alterable_base = alterable_base;
        }
        self
    }

    pub(crate) const fn alterable_base(&self) -> Option<bool> {
        match self {
            Self::Base(_) => Some(true),
            Self::Builtin(definition) => definition.alterable_base,
            _ => Some(false),
        }
    }

    /// Known PostgreSQL storage strategy.
    #[must_use]
    pub const fn storage(&self) -> Option<TypeStorage> {
        match self {
            Self::Builtin(definition) | Self::Base(definition) => definition.storage,
            _ => None,
        }
    }

    pub(crate) const fn with_storage(mut self, storage: Option<TypeStorage>) -> Self {
        self.set_storage(storage);
        self
    }

    pub(crate) const fn set_storage(&mut self, storage: Option<TypeStorage>) {
        if let Self::Builtin(definition) | Self::Base(definition) = self {
            definition.storage = storage;
        }
    }

    pub(crate) const fn is_shell(&self) -> bool {
        matches!(self, Self::Shell(_))
    }

    pub(crate) fn has_postgres_array_type(&self) -> bool {
        match self {
            Self::Shell(_) => false,
            Self::Builtin(definition) => {
                let Some(name) = definition.reference.full_name() else {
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
                match definition.category.map(TypeCategory::code) {
                    Some('P') => matches!(name.name().as_str(), "cstring" | "record"),
                    Some('Z') => name.name().as_str() == "char",
                    Some('X') => false,
                    _ => true,
                }
            }
            _ => true,
        }
    }

    pub(crate) fn base(name: &FullName, category: TypeCategory, collatable: bool) -> Self {
        Self::Base(BuiltinTypeDefinition {
            reference: TypeReference::concrete_type_ref(name, false),
            category: Some(category),
            collatable: Some(collatable),
            privilege_declarations: Vec::new(),
            applied_alter_locations: Vec::new(),
            creation_location: None,
            physical_layout: None,
            alterable_base: None,
            storage: None,
            base_type_options: None,
        })
    }

    pub(crate) const fn is_builtin(&self) -> bool {
        matches!(self, Self::Builtin(_))
    }

    pub(crate) const fn is_relation_type(&self) -> bool {
        matches!(self, Self::TableRef(_, _))
    }
    pub(crate) const fn is_domain(&self) -> bool {
        matches!(self, Self::Domain(_))
    }
    /// Ownership retained by a standalone type definition.
    /// Table row types obtain ownership from their referenced relation.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        match self {
            Self::Enum(definition) => definition.owner(),
            Self::CompositeType(definition) => definition.owner(),
            Self::Domain(definition) => definition.owner(),
            _ => None,
        }
    }
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) -> bool {
        match self {
            Self::Enum(definition) => definition.change_owner(owner),
            Self::CompositeType(definition) => definition.change_owner(owner),
            Self::Domain(definition) => definition.change_owner(owner),
            _ => return false,
        }
        true
    }

    pub(crate) const fn domain_base(&self) -> Option<&TypeReference> {
        if let Self::Domain(domain) = self {
            domain.base_type()
        } else {
            None
        }
    }
    pub(crate) const fn has_structural_ordering(&self) -> bool {
        matches!(
            self,
            Self::Enum(_)
                | Self::CompositeType(_)
                | Self::TableRef(..)
                | Self::ImplicitComposite(_)
        )
    }

    /// type is array?
    #[must_use]
    pub fn is_array(&self) -> Option<bool> {
        match self {
            Self::Array(_) => Some(true),
            Self::Enum(_) | Self::Shell(_) => Some(false),
            Self::CompositeType(_) => Some(false),
            Self::Domain(create_domain) => create_domain.type_ref().is_array(),
            Self::Builtin(definition) | Self::Base(definition) => definition.reference.is_array(),
            Self::TableRef(_, type_reference) => type_reference.is_array(),
            Self::ImplicitComposite(_) => Some(false),
        }
    }

    /// table definition reference
    #[must_use]
    pub fn table_ref(table_name: &TableName, id: TableId) -> Self {
        let tr = TypeReference::from_full_name(table_name.full_name().clone());
        Self::TableRef(id, tr)
    }

    /// Borrowed declaration reference; anonymous rows and structural arrays have none.
    #[must_use]
    pub const fn type_reference(&self) -> Option<&TypeReference> {
        match self {
            Self::Array(_) => None,
            Self::Enum(definition) => Some(definition.type_ref()),
            Self::Builtin(definition) | Self::Base(definition) => Some(&definition.reference),
            Self::Domain(ct) => Some(ct.type_ref()),
            Self::CompositeType(ct) => ct.type_ref().as_ref(),
            Self::TableRef(_, tr) => Some(tr),
            Self::Shell(shell) => Some(&shell.reference),
            Self::ImplicitComposite(_) => None,
        }
    }

    /// Nominal catalog name; anonymous rows and structural arrays have none.
    #[must_use]
    pub fn full_name(&self) -> Option<&FullName> {
        match self {
            Self::Array(_) => None,
            Self::Enum(create_enum) => Some(create_enum.name()),
            Self::CompositeType(create_composite_type) => create_composite_type.name(),
            Self::Domain(create_domain) => Some(create_domain.name()),
            Self::Builtin(definition) | Self::Base(definition) => definition.reference.full_name(),
            Self::TableRef(_, reference) => reference.full_name(),
            Self::Shell(shell) => shell.reference.full_name(),
            Self::ImplicitComposite(_) => None,
        }
    }

    /// Construct a nominal type with an explicit collation fact and no category.
    #[must_use]
    pub fn builtin(full_name: &FullName, collatable: Option<bool>) -> Self {
        Self::builtin_with_category(full_name, None, collatable)
    }
}

impl TypeDefinition {
    /// test a type is composite type
    #[must_use]
    pub const fn is_composite_type(&self) -> bool {
        matches!(&self, Self::CompositeType(_))
    }

    pub(crate) fn typed_table_columns(&self) -> Option<ColumnCollection> {
        match self {
            Self::CompositeType(composite) => Some(composite.typed_table_columns()),
            _ => None,
        }
    }

    /// enumelate members
    #[must_use]
    pub fn get_composite_type_columns(&self) -> ColumnCollection {
        match &self {
            Self::CompositeType(ct) => ct.get_column_collection(),
            _ => unreachable!(),
        }
    }

    pub(crate) fn row_table_name(&self, context: &impl ParseContext) -> Option<TableName> {
        match self {
            Self::TableRef(id, _) => Some(TableName::from(context.get_table_by_id(*id)?.0.clone())),
            Self::Domain(domain) => domain.row_table_name(context),
            _ => None,
        }
    }

    pub(crate) fn row_columns(&self, context: &impl ParseContext) -> Option<ColumnCollection> {
        match self {
            Self::TableRef(id, _) => Some(context.get_table_by_id(*id)?.1.function_row_columns()),
            Self::Domain(domain) => domain.base_type()?.row_columns(context),
            _ => self.owned_row_columns(),
        }
    }

    /// Row fields carried entirely by owned definitions, without catalog lookup.
    pub(crate) fn owned_row_columns(&self) -> Option<ColumnCollection> {
        match self {
            Self::CompositeType(composite) => Some(composite.get_column_collection()),
            Self::ImplicitComposite(columns) => Some(columns.clone()),
            Self::Domain(domain) => domain.base_type()?.owned_row_columns(),
            _ => None,
        }
    }

    /// get member type
    pub fn get_member_type<TParseContext>(
        &self,
        context: &TParseContext,
        member: &str,
    ) -> Option<TypeReference>
    where
        TParseContext: ParseContext,
    {
        self.member_type_from_catalog(context, member)
    }
}

#[cfg(test)]
mod domain_member_tests {
    use crate::test_helpers::{TestParseContext, record as dynamic_types_record};

    use crate::{
        names::FullName,
        sem::{CreateDomain, CreateEnum, TypeDefinition, TypeReference},
        test_helpers,
    };

    #[rstest::rstest]
    #[case::direct("leaf_d", "n", Some("scalar_d"))]
    #[case::nested("leaf_dd", "n", Some("scalar_d"))]
    #[case::domain_field("outer_d", "item", Some("leaf_dd"))]
    #[case::table_row("table_d", "n", Some("scalar_d"))]
    #[case::missing("leaf_dd", "missing", None)]
    #[case::scalar("scalar_d", "n", None)]
    #[case::array("arr_d", "n", None)]
    fn shared_member_lookup_preserves_field_identity(
        #[case] source: &str,
        #[case] member: &str,
        #[case] expected: Option<&str>,
    ) {
        let context = test_helpers::composite_domains_context(false).unwrap();
        let source = test_helpers::composite_domains_reference(source);
        let definition = source.definition_from_catalog(&context).unwrap();
        assert_eq!(
            definition.get_member_type(&context, member),
            expected.map(|name| test_helpers::composite_domains_reference(name).bind_in(&context))
        );
    }

    #[test]
    fn owned_domain_layers_resolve_without_a_catalog_name() {
        let context = TestParseContext::default();
        let field = test_helpers::composite_domains_reference("scalar_d");
        let record = dynamic_types_record(&field);
        let inner = TypeReference::dynamic(&TypeDefinition::from(&CreateDomain::new(
            &test_helpers::composite_domains_reference("inner"),
            &Some(record),
        )));
        let outer = TypeDefinition::from(&CreateDomain::new(
            &test_helpers::composite_domains_reference("outer"),
            &Some(inner),
        ));
        assert_eq!(outer.get_member_type(&context, "n"), Some(field));
    }

    #[rstest::rstest]
    fn incomplete_and_cyclic_bases_do_not_resolve_or_fabricate_diagnostics(
        #[values(false, true)] cyclic: bool,
    ) {
        let mut context = test_helpers::domain_casts_context();
        let first = test_helpers::composite_domains_reference("first");
        let second = test_helpers::domain(&mut context, "second", Some(&first));
        test_helpers::domain(&mut context, "first", Some(&second));
        let missing = test_helpers::domain(&mut context, "missing", None);
        let source = if cyclic { first } else { missing };
        assert!(source.row_columns(&context).is_none());
        assert!(source.member_access_problem(&context, "n").is_none());
        assert!(
            source
                .definition_from_catalog(&context)
                .unwrap()
                .get_member_type(&context, "n")
                .is_none()
        );
    }

    #[rstest::rstest]
    fn enum_and_enum_domain_use_the_non_composite_diagnostic(#[values(false, true)] wrapped: bool) {
        let mut context = test_helpers::domain_casts_context();
        let enumeration = TypeReference::dynamic(&TypeDefinition::from(&CreateEnum::new(
            &FullName::with_schema("public", "mood"),
            &["ok".to_owned()],
        )));
        let domain = test_helpers::domain(&mut context, "mood_d", Some(&enumeration));
        let source = if wrapped { domain } else { enumeration };
        assert_eq!(
            source.member_access_problem(&context, "n").unwrap().code(),
            "member_access_requires_composite_type"
        );
        if let Some(owned) = source.type_definition() {
            assert!(owned.get_member_type(&context, "n").is_none());
            return;
        }
        assert!(
            source
                .definition_from_catalog(&context)
                .unwrap()
                .get_member_type(&context, "n")
                .is_none()
        );
    }
}

impl TypeDefinition {
    pub(crate) fn member_type_from_catalog<TCatalog: ParseContext>(
        &self,
        context: &TCatalog,
        member: &str,
    ) -> Option<TypeReference> {
        self.row_columns(context)?
            .get_column_def(&ColumnName::from(member))?
            .get_type_cloned()
    }
}

impl From<&CreateEnum> for TypeDefinition {
    fn from(value: &CreateEnum) -> Self {
        Self::Enum(value.clone())
    }
}

impl From<&CreateCompositeType> for TypeDefinition {
    fn from(value: &CreateCompositeType) -> Self {
        Self::CompositeType(value.clone())
    }
}

impl From<&CreateDomain> for TypeDefinition {
    fn from(value: &CreateDomain) -> Self {
        Self::Domain(value.clone())
    }
}

/// Well-known Postgres Built-In types
pub struct PgBuiltInType {}

impl PgBuiltInType {
    fn builtin_reference(builtin_type_name: &'static str) -> TypeReference {
        TypeReference::from_full_name(FullName::new(
            &None,
            &Some(SchemaName::from("pg_catalog")),
            &LocalName::from(builtin_type_name),
        ))
    }

    /// get built-in boolean type reference
    #[must_use]
    pub fn bool() -> TypeReference {
        Self::builtin_reference("bool")
    }

    /// get built-in `int2` type reference
    #[must_use]
    pub fn int2() -> TypeReference {
        Self::builtin_reference("int2")
    }

    /// get built-in `int4` type reference
    #[must_use]
    pub fn int4() -> TypeReference {
        Self::builtin_reference("int4")
    }

    /// get built-in `int8` type reference
    #[must_use]
    pub fn int8() -> TypeReference {
        Self::builtin_reference("int8")
    }
}

#[cfg(test)]
mod builtin_integer_type_tests {
    use crate::{
        names::FullName,
        sem::{PgBuiltInType, TypeReference},
    };

    #[rstest::rstest]
    #[case::int2(PgBuiltInType::int2(), "int2")]
    #[case::int4(PgBuiltInType::int4(), "int4")]
    #[case::int8(PgBuiltInType::int8(), "int8")]
    fn returns_explicit_integer_identity(
        #[case] actual: TypeReference,
        #[case] expected_name: &str,
    ) {
        let expected = TypeReference::concrete_type_ref(
            &FullName::with_schema("pg_catalog", expected_name),
            false,
        );
        assert_eq!(actual, expected);
    }
}

impl PgBuiltInType {
    /// get built-in `numeric` type reference
    #[must_use]
    pub fn numeric() -> TypeReference {
        Self::builtin_reference("numeric")
    }

    /// get built-in `text` type reference
    #[must_use]
    pub fn text() -> TypeReference {
        Self::builtin_reference("text")
    }

    /// get built-in `varbit` type reference
    #[must_use]
    pub fn varbit() -> TypeReference {
        Self::builtin_reference("varbit")
    }
}

impl TypeDefinition {
    /// Recorded privilege declarations on the nominal type.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        match self {
            Self::Builtin(value) | Self::Base(value) => &value.privilege_declarations,
            Self::Domain(value) => value.privilege_declarations(),
            Self::CompositeType(value) => value.privilege_declarations(),
            Self::Enum(value) => value.privilege_declarations(),
            _ => &[],
        }
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) -> bool {
        match self {
            Self::Builtin(value) | Self::Base(value) => {
                value.privilege_declarations.push(declaration.clone())
            }
            Self::Domain(value) => value.append_privilege(declaration),
            Self::CompositeType(value) => value.append_privilege(declaration),
            Self::Enum(value) => value.append_privilege(declaration),
            _ => return false,
        }
        true
    }
}
