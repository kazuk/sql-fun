use crate::payloads::{DescribeDefinition, DescribeMetadata};

/// Typed definition of an extension.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeExtensionDefinition {
    /// The retained subset of the extension's properties.
    attributes: DescribeMetadata<DescribeExtensionAttributes>,
    /// An extension has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeExtensionAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeExtensionAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::Extension(DescribeExtensionDefinition {
            attributes,
            children,
        })
    }
}

/// Retained extension properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeExtensionAttributes {
    /// Effective installation schema, when known.
    schema: Option<String>,
    /// SQL declaration, if retained for this installation.
    declaration: Option<DescribeExtensionDeclaration>,
}

impl DescribeExtensionAttributes {
    /// Construct the retained extension properties.
    #[must_use]
    pub const fn new(
        schema: Option<String>,
        declaration: Option<DescribeExtensionDeclaration>,
    ) -> Self {
        Self {
            schema,
            declaration,
        }
    }
}

/// Options explicitly recorded for CREATE EXTENSION.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeExtensionDeclaration {
    /// Explicit SCHEMA clause.
    schema: Option<String>,
    /// Whether IF NOT EXISTS was specified.
    if_not_exists: bool,
}

impl DescribeExtensionDeclaration {
    /// Construct the SQL declaration options.
    #[must_use]
    pub const fn new(schema: Option<String>, if_not_exists: bool) -> Self {
        Self {
            schema,
            if_not_exists,
        }
    }
}
