use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeTypeReference};

/// Typed definition of a cast.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeCastDefinition {
    /// The retained cast properties.
    attributes: DescribeMetadata<DescribeCastAttributes>,
    /// A cast has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeCastAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeCastAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::Cast(DescribeCastDefinition {
            attributes,
            children,
        })
    }
}

/// Use permitted by the retained cast declaration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeCastContext {
    /// Implicit conversion preferred during resolution.
    PreferredImplicit,
    /// Implicit conversion.
    Implicit,
    /// Assignment conversion.
    Assignment,
    /// Explicit conversion only.
    Explicit,
    /// Identity conversion.
    NoConversion,
}

/// Retained mechanism and function identity.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(tag = "kind")]
pub enum DescribeCastMethod {
    /// Binary compatible types.
    Binary,
    /// Output followed by input.
    InOut,
    /// Builtin conversion function.
    BuiltinFunction {
        /// Signature as stored in the builtin catalog.
        signature: String,
    },
    /// Schema conversion function.
    SchemaFunction {
        /// Qualified name components.
        name: Vec<String>,
        /// Ordered argument types identifying the overload.
        arguments: Vec<Option<DescribeTypeReference>>,
    },
}

/// Properties of a declared cast.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeCastAttributes {
    /// Input type.
    source: DescribeTypeReference,
    /// Output type.
    target: DescribeTypeReference,
    /// Permitted use.
    context: DescribeCastContext,
    /// Conversion mechanism, when retained.
    method: DescribeMetadata<DescribeCastMethod>,
}

impl DescribeCastAttributes {
    /// Describe an ordered conversion.
    #[must_use]
    pub const fn new(
        source: DescribeTypeReference,
        target: DescribeTypeReference,
        context: DescribeCastContext,
        method: DescribeMetadata<DescribeCastMethod>,
    ) -> Self {
        Self {
            source,
            target,
            context,
            method,
        }
    }
}
