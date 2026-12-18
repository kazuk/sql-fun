use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeOperatorFamilyMember};

/// Typed definition of a PostgreSQL operator family.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorFamilyDefinition {
    /// The retained PostgreSQL operator family properties.
    attributes: DescribeMetadata<DescribeOperatorFamilyAttributes>,
    /// All retained members of the family.
    children: DescribeMetadata<Vec<DescribeOperatorFamilyMember>>,
}

impl
    From<(
        DescribeMetadata<DescribeOperatorFamilyAttributes>,
        DescribeMetadata<Vec<DescribeOperatorFamilyMember>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeOperatorFamilyAttributes>,
            DescribeMetadata<Vec<DescribeOperatorFamilyMember>>,
        ),
    ) -> Self {
        Self::OperatorFamily(DescribeOperatorFamilyDefinition {
            attributes,
            children,
        })
    }
}

/// Properties of the selected operator family.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorFamilyAttributes {
    /// Qualified family name components.
    name: Vec<String>,
    /// Index access method.
    access_method: String,
}

impl DescribeOperatorFamilyAttributes {
    /// Construct from the exact family key.
    #[must_use]
    pub const fn new(name: Vec<String>, access_method: String) -> Self {
        Self {
            name,
            access_method,
        }
    }
}
