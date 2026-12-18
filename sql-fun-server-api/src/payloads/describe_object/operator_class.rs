use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeTypeReference};

/// Typed definition of a PostgreSQL operator class.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorClassDefinition {
    /// The retained PostgreSQL operator class properties.
    attributes: DescribeMetadata<DescribeOperatorClassAttributes>,
    /// Members owned by this class.
    children: DescribeMetadata<Vec<DescribeOperatorClassMember>>,
}

impl
    From<(
        DescribeMetadata<DescribeOperatorClassAttributes>,
        DescribeMetadata<Vec<DescribeOperatorClassMember>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeOperatorClassAttributes>,
            DescribeMetadata<Vec<DescribeOperatorClassMember>>,
        ),
    ) -> Self {
        Self::OperatorClass(DescribeOperatorClassDefinition {
            attributes,
            children,
        })
    }
}

/// Properties of the selected operator class.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorClassAttributes {
    /// Qualified class name components.
    name: Vec<String>,
    /// Index access method.
    access_method: String,
    /// Method-qualified family resource ID.
    family: String,
    /// Catalog input type name components.
    input_type: Vec<String>,
    /// Whether this is the default for the input type and method.
    default: bool,
    /// Catalog storage type name components when recorded.
    storage: Option<Vec<String>>,
}

impl DescribeOperatorClassAttributes {
    /// Construct from retained catalog properties.
    #[must_use]
    pub const fn new(
        name: Vec<String>,
        access_method: String,
        family: String,
        input_type: Vec<String>,
        default: bool,
        storage: Option<Vec<String>>,
    ) -> Self {
        Self {
            name,
            access_method,
            family,
            input_type,
            default,
            storage,
        }
    }
}

/// A class-owned strategy operator or support function.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorClassMember {
    /// Meaning of the number.
    kind: DescribeOperatorClassMemberKind,
    /// Strategy or support number.
    number: i32,
    /// Left slot type.
    left: DescribeTypeReference,
    /// Right slot type.
    right: DescribeTypeReference,
    /// Retained object name components.
    name: Vec<String>,
    /// Ordering family resource ID for an ordering operator.
    order_family: Option<String>,
}

impl DescribeOperatorClassMember {
    /// Construct from retained catalog properties.
    #[must_use]
    pub const fn new(
        kind: DescribeOperatorClassMemberKind,
        number: i32,
        left: DescribeTypeReference,
        right: DescribeTypeReference,
        name: Vec<String>,
        order_family: Option<String>,
    ) -> Self {
        Self {
            kind,
            number,
            left,
            right,
            name,
            order_family,
        }
    }
}

/// Kind of class member.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeOperatorClassMemberKind {
    /// Strategy operator.
    Operator,
    /// Support function.
    Function,
}
