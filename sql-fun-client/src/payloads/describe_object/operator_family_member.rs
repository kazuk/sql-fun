use crate::payloads::DescribeTypeReference;

/// An operator family member representing a strategy operator or support function.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorFamilyMember {
    /// Meaning of the number.
    kind: DescribeOperatorFamilyMemberKind,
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

impl DescribeOperatorFamilyMember {
    /// Construct from retained catalog properties.
    #[must_use]
    pub const fn new(
        kind: DescribeOperatorFamilyMemberKind,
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

/// Kind of operator family member.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeOperatorFamilyMemberKind {
    /// Strategy operator.
    Operator,
    /// Support function.
    Function,
}

impl DescribeOperatorFamilyMemberKind {
    /// A strategy operator.
    #[must_use]
    pub const fn operator() -> Self {
        Self::Operator
    }

    /// A support function.
    #[must_use]
    pub const fn function() -> Self {
        Self::Function
    }
}
