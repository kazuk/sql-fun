use crate::payloads::{DescribeDefinition, DescribeMetadata};

/// Typed definition of a foreign server.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeForeignServerDefinition {
    /// Partial when the wrapper is visible; otherwise its attributes are not retained.
    attributes: DescribeMetadata<DescribeForeignServerAttributes>,
    /// A foreign server has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeForeignServerAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeForeignServerAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::ForeignServer(DescribeForeignServerDefinition {
            attributes,
            children,
        })
    }
}

/// The catalog retains the wrapper binding but omits OPTIONS, TYPE and VERSION.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeForeignServerAttributes {
    /// Resolved database-wide foreign data wrapper name.
    wrapper: String,
}

impl DescribeForeignServerAttributes {
    /// Construct attributes from the resolved wrapper name.
    #[must_use]
    pub const fn new(wrapper: String) -> Self {
        Self { wrapper }
    }
}
