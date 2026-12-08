use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration, DescribeTypeReference,
};

/// The retained definition of a catalog type.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTypeDefinition {
    attributes: DescribeMetadata<DescribeTypeAttributes>,
    children: DescribeMetadata<DescribeTypeChildren>,
}

impl
    From<(
        DescribeMetadata<DescribeTypeAttributes>,
        DescribeMetadata<DescribeTypeChildren>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeTypeAttributes>,
            DescribeMetadata<DescribeTypeChildren>,
        ),
    ) -> Self {
        Self::Type(DescribeTypeDefinition {
            attributes,
            children,
        })
    }
}

/// Type properties retained by the selected catalog.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTypeAttributes {
    form: DescribeTypeForm,
    /// PostgreSQL type category code, where known.
    category: Option<char>,
    owner: Option<String>,
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
}

impl DescribeTypeAttributes {
    /// Construct the type properties.
    #[must_use]
    pub fn new(
        form: DescribeTypeForm,
        category: Option<char>,
        owner: Option<&str>,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    ) -> Self {
        Self {
            form,
            category,
            owner: owner.map(str::to_owned),
            privilege_declarations,
        }
    }
}

/// Definition forms distinguished by the catalog.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "form", rename_all = "snake_case")]
pub enum DescribeTypeForm {
    /// Builtin catalog entry, which may retain physical properties and an array element.
    Builtin(DescribeBuiltinType),
    /// Base type defined by schema DDL.
    Base(DescribeBaseType),
    /// A declared type awaiting its full definition.
    Shell,
    /// Enumerated type.
    Enum,
    /// Composite type.
    Composite,
    /// Domain over a retained base type.
    Domain(DescribeDomainType),
    /// Structural array.
    Array(DescribeArrayType),
    /// Implicit type defined by a relation.
    RelationRow(DescribeRelationRowType),
    /// Anonymous composite definition.
    ImplicitComposite,
}

impl DescribeTypeForm {
    /// Construct the retained builtin definition.
    #[must_use]
    pub fn builtin(
        properties: DescribePhysicalTypeProperties,
        alterable_base: Option<bool>,
        array_catalog_name: Option<&str>,
        element: Option<DescribeTypeReference>,
    ) -> Self {
        Self::Builtin(DescribeBuiltinType {
            properties,
            alterable_base,
            array_catalog_name: array_catalog_name.map(str::to_owned),
            element,
        })
    }

    /// Construct the retained base definition.
    #[must_use]
    pub const fn base(properties: DescribePhysicalTypeProperties) -> Self {
        Self::Base(DescribeBaseType { properties })
    }

    /// Construct the retained domain definition.
    #[must_use]
    pub fn domain(
        base_type: Option<DescribeTypeReference>,
        requested_base: Option<&str>,
        collation: Option<DescribeTypeCollation>,
    ) -> Self {
        Self::Domain(DescribeDomainType {
            base_type,
            requested_base: requested_base.map(str::to_owned),
            collation,
        })
    }

    /// Construct the retained array definition.
    #[must_use]
    pub const fn array(element: DescribeTypeReference) -> Self {
        Self::Array(DescribeArrayType { element })
    }

    /// Construct the retained relation row definition.
    #[must_use]
    pub fn relation_row(relation: &str, resource_id: Option<&str>) -> Self {
        Self::RelationRow(DescribeRelationRowType {
            relation: relation.to_owned(),
            resource_id: resource_id.map(str::to_owned),
        })
    }
}

/// Retained physical and collation properties of a nominal type.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribePhysicalTypeProperties {
    collatable: Option<bool>,
    layout: Option<DescribePhysicalTypeLayout>,
    storage: Option<DescribeTypeStorage>,
}

impl DescribePhysicalTypeProperties {
    /// Construct the recorded properties.
    #[must_use]
    pub const fn new(
        collatable: Option<bool>,
        layout: Option<DescribePhysicalTypeLayout>,
        storage: Option<DescribeTypeStorage>,
    ) -> Self {
        Self {
            collatable,
            layout,
            storage,
        }
    }
}

/// Recorded PostgreSQL storage strategy.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeTypeStorage {
    /// Inline without compression.
    Plain,
    /// Out-of-line storage without compression.
    External,
    /// Compression and out-of-line storage.
    Extended,
    /// Prefer inline storage with compression.
    Main,
}

/// Recorded PostgreSQL representation of a type value.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribePhysicalTypeLayout {
    /// Byte length or negative PostgreSQL layout code.
    length: i16,
    /// PostgreSQL alignment code.
    alignment: char,
    by_value: bool,
}

impl DescribePhysicalTypeLayout {
    /// Construct a recorded physical layout.
    #[must_use]
    pub const fn new(length: i16, alignment: char, by_value: bool) -> Self {
        Self {
            length,
            alignment,
            by_value,
        }
    }
}

/// Ordered elements retained by a type definition.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "form", rename_all = "snake_case")]
pub enum DescribeTypeChildren {
    /// Enum labels in catalog order.
    Enum(DescribeEnumLabels),
    /// Composite fields in catalog order.
    Composite(DescribeCompositeFields),
}

impl DescribeTypeChildren {
    /// Construct the retained enum definition.
    #[must_use]
    pub fn enumeration<'a>(labels: impl IntoIterator<Item = &'a str>) -> Self {
        Self::Enum(DescribeEnumLabels {
            labels: labels.into_iter().map(str::to_owned).collect(),
        })
    }

    /// Construct the retained composite definition.
    #[must_use]
    pub const fn composite(fields: Vec<DescribeTypeField>) -> Self {
        Self::Composite(DescribeCompositeFields { fields })
    }
}

/// Retained composite field.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTypeField {
    name: String,
    sql_type: Option<DescribeTypeReference>,
    requested_type: Option<String>,
    not_null: Option<bool>,
    collation: Option<DescribeTypeCollation>,
}

impl DescribeTypeField {
    /// Construct a field and its declaration details.
    #[must_use]
    pub fn new(
        name: &str,
        sql_type: Option<DescribeTypeReference>,
        requested_type: Option<&str>,
        not_null: Option<bool>,
        collation: Option<DescribeTypeCollation>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            sql_type,
            requested_type: requested_type.map(str::to_owned),
            not_null,
            collation,
        }
    }
}

/// Requested collation name and its retained catalog binding.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTypeCollation {
    requested: String,
    resolved: Option<String>,
}

impl DescribeTypeCollation {
    /// Construct a collation declaration with its resolved name.
    #[must_use]
    pub fn new(requested: &str, resolved: Option<&str>) -> Self {
        Self {
            requested: requested.to_owned(),
            resolved: resolved.map(str::to_owned),
        }
    }
}

/// A builtin type and its retained catalog properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeBuiltinType {
    /// Retained physical and collation properties.
    properties: DescribePhysicalTypeProperties,
    /// Whether PostgreSQL records this builtin as an alterable base type.
    alterable_base: Option<bool>,
    /// Recorded qualified name of the corresponding array type.
    array_catalog_name: Option<String>,
    /// Element identified by the retained array catalog mapping.
    element: Option<DescribeTypeReference>,
}

/// Retained properties of a base type.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeBaseType {
    /// Retained physical and collation properties.
    properties: DescribePhysicalTypeProperties,
}

/// Retained domain base and collation.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeDomainType {
    /// Resolved domain base type and declaration modifiers.
    base_type: Option<DescribeTypeReference>,
    /// Retained declaration spelling of the base type.
    requested_base: Option<String>,
    /// Explicit collation declaration, if present.
    collation: Option<DescribeTypeCollation>,
}

/// Retained structural array element.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeArrayType {
    /// Structural element type.
    element: DescribeTypeReference,
}

/// Retained identity of the generating relation.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeRelationRowType {
    /// Qualified name of the generating relation.
    relation: String,
    /// Exact identity of the relation when it resolves.
    resource_id: Option<String>,
}

/// Labels retained by an enum type.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeEnumLabels {
    /// Ordered labels.
    labels: Vec<String>,
}

/// Fields retained by a composite type.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeCompositeFields {
    /// Ordered field definitions.
    fields: Vec<DescribeTypeField>,
}
