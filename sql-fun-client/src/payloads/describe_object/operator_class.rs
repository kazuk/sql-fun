use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeOperatorFamilyMember};

/// Typed definition of a PostgreSQL operator class.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorClassDefinition {
    /// The retained PostgreSQL operator class properties.
    attributes: DescribeMetadata<DescribeOperatorClassAttributes>,
    /// Members owned by this class.
    children: DescribeMetadata<Vec<DescribeOperatorFamilyMember>>,
}

impl
    From<(
        DescribeMetadata<DescribeOperatorClassAttributes>,
        DescribeMetadata<Vec<DescribeOperatorFamilyMember>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeOperatorClassAttributes>,
            DescribeMetadata<Vec<DescribeOperatorFamilyMember>>,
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
