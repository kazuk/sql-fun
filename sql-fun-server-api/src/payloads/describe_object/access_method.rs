use crate::payloads::{DescribeDefinition, DescribeMetadata};

/// Typed definition of an access method.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeAccessMethodDefinition {
    /// The retained access method properties.
    attributes: DescribeMetadata<DescribeAccessMethodAttributes>,
    /// An access method has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeAccessMethodAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeAccessMethodAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::AccessMethod(DescribeAccessMethodDefinition {
            attributes,
            children,
        })
    }
}

/// Declared properties of an access method.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeAccessMethodAttributes {
    /// Object category supported by this method.
    kind: DescribeAccessMethodKind,
    /// Handler identifier components in declaration order.
    handler: Vec<String>,
}

impl DescribeAccessMethodAttributes {
    /// Construct the retained access method properties.
    #[must_use]
    pub const fn new(kind: DescribeAccessMethodKind, handler: Vec<String>) -> Self {
        Self { kind, handler }
    }
}

/// Object category supported by an access method.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DescribeAccessMethodKind {
    /// Table storage.
    Table,
    /// Index storage.
    Index,
}

impl DescribeAccessMethodKind {
    /// Construct the kind for a table access method.
    #[must_use]
    pub const fn table() -> Self {
        Self::Table
    }

    /// Construct the kind for an index access method.
    #[must_use]
    pub const fn index() -> Self {
        Self::Index
    }
}
