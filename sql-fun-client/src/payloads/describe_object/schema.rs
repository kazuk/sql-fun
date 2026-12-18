use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration, DescribePrivilegeRole,
};

/// Typed definition of a schema.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeSchemaDefinition {
    /// The retained schema properties.
    attributes: DescribeMetadata<DescribeSchemaAttributes>,
    /// Statements embedded in CREATE SCHEMA, in source order.
    children: DescribeMetadata<Vec<DescribeSchemaElement>>,
}

impl
    From<(
        DescribeMetadata<DescribeSchemaAttributes>,
        DescribeMetadata<Vec<DescribeSchemaElement>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeSchemaAttributes>,
            DescribeMetadata<Vec<DescribeSchemaElement>>,
        ),
    ) -> Self {
        Self::Schema(DescribeSchemaDefinition {
            attributes,
            children,
        })
    }
}

/// Retained schema properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeSchemaAttributes {
    /// Exact catalog name.
    name: String,
    /// Whether the establishing statement used IF NOT EXISTS.
    if_not_exists: bool,
    /// Explicit or subsequently assigned owner.
    owner: Option<DescribePrivilegeRole>,
    /// Recorded GRANT and REVOKE statements in order.
    privileges: Vec<DescribePrivilegeDeclaration>,
    /// Recorded schema comment.
    comment: Option<String>,
    /// Owning extension when recorded.
    extension: Option<String>,
}
impl DescribeSchemaAttributes {
    /// Construct a schema from its retained definition.
    #[must_use]
    pub const fn new(
        name: String,
        if_not_exists: bool,
        owner: Option<DescribePrivilegeRole>,
        privileges: Vec<DescribePrivilegeDeclaration>,
        comment: Option<String>,
        extension: Option<String>,
    ) -> Self {
        Self {
            name,
            if_not_exists,
            owner,
            privileges,
            comment,
            extension,
        }
    }
}

/// A statement embedded in the original schema declaration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum DescribeSchemaElement {
    /// An inline statement without a resolved definition.
    Unknown,
    /// Table name components.
    Table(Vec<String>),
    /// View name components.
    View(Vec<String>),
    /// Sequence name components.
    Sequence(Vec<String>),
    /// Index name components.
    Index(Vec<String>),
    /// Trigger name and optional parent relation.
    Trigger(DescribeSchemaTrigger),
    /// Privileges declared inline.
    Privileges(DescribePrivilegeDeclaration),
}

impl DescribeSchemaElement {
    /// Preserve the position of an unresolved statement.
    #[must_use]
    pub const fn unknown() -> Self {
        Self::Unknown
    }

    /// An inline table declaration.
    #[must_use]
    pub const fn table(name: Vec<String>) -> Self {
        Self::Table(name)
    }
    /// An inline view declaration.
    #[must_use]
    pub const fn view(name: Vec<String>) -> Self {
        Self::View(name)
    }
    /// An inline sequence declaration.
    #[must_use]
    pub const fn sequence(name: Vec<String>) -> Self {
        Self::Sequence(name)
    }
    /// An inline index declaration.
    #[must_use]
    pub const fn index(name: Vec<String>) -> Self {
        Self::Index(name)
    }
    /// An inline privileges declaration.
    #[must_use]
    pub const fn privileges(declaration: DescribePrivilegeDeclaration) -> Self {
        Self::Privileges(declaration)
    }
    /// An inline trigger declaration.
    #[must_use]
    pub const fn trigger(name: Vec<String>, relation: Option<Vec<String>>) -> Self {
        Self::Trigger(DescribeSchemaTrigger { name, relation })
    }
}

/// Identity of an inline trigger.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeSchemaTrigger {
    /// Trigger name components.
    name: Vec<String>,
    /// Parent relation components.
    relation: Option<Vec<String>>,
}
