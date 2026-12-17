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

impl DescribeCastContext {
    /// Prefer this implicit conversion during resolution.
    #[must_use]
    pub const fn preferred_implicit() -> Self {
        Self::PreferredImplicit
    }

    /// Allow implicit conversion.
    #[must_use]
    pub const fn implicit() -> Self {
        Self::Implicit
    }

    /// Allow assignment conversion.
    #[must_use]
    pub const fn assignment() -> Self {
        Self::Assignment
    }

    /// Require explicit conversion.
    #[must_use]
    pub const fn explicit() -> Self {
        Self::Explicit
    }

    /// Represent an identity conversion.
    #[must_use]
    pub const fn no_conversion() -> Self {
        Self::NoConversion
    }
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
    BuiltinFunction(DescribeCastBuiltinFunction),
    /// Schema conversion function.
    SchemaFunction(DescribeCastSchemaFunction),
}

/// Original conversion function signature from the builtin catalog.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeCastBuiltinFunction {
    signature: String,
}

/// Qualified conversion function name and ordered overload arguments.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeCastSchemaFunction {
    name: Vec<String>,
    arguments: Vec<Option<DescribeTypeReference>>,
}

impl DescribeCastMethod {
    /// Reuse the binary representation.
    #[must_use]
    pub const fn binary() -> Self {
        Self::Binary
    }

    /// Convert using the output and input functions.
    #[must_use]
    pub const fn in_out() -> Self {
        Self::InOut
    }

    /// Identify a builtin conversion by its recorded signature.
    #[must_use]
    pub fn builtin_function(signature: &str) -> Self {
        Self::BuiltinFunction(DescribeCastBuiltinFunction {
            signature: signature.to_owned(),
        })
    }

    /// Identify a schema conversion by its exact overload.
    #[must_use]
    pub const fn schema_function(
        name: Vec<String>,
        arguments: Vec<Option<DescribeTypeReference>>,
    ) -> Self {
        Self::SchemaFunction(DescribeCastSchemaFunction { name, arguments })
    }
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
