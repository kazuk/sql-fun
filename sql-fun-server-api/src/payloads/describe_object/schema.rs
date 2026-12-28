use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration, DescribePrivilegeRole,
};

/// Typed definition of a schema.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeSchemaDefinition {
    /// The retained schema properties.
    attributes: DescribeMetadata<DescribeSchemaAttributes>,
    /// Schema descriptions have no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeSchemaAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeSchemaAttributes>,
            DescribeMetadata<()>,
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
        owner: Option<DescribePrivilegeRole>,
        privileges: Vec<DescribePrivilegeDeclaration>,
        comment: Option<String>,
        extension: Option<String>,
    ) -> Self {
        Self {
            name,
            owner,
            privileges,
            comment,
            extension,
        }
    }
}
