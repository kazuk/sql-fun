use crate::payloads::{DescribeDefinition, DescribeMetadata};
use std::collections::BTreeMap;

/// Typed definition of a PostgreSQL tablespace.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTablespaceDefinition {
    attributes: DescribeMetadata<DescribeTablespaceAttributes>,
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeTablespaceAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeTablespaceAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::Tablespace(DescribeTablespaceDefinition {
            attributes,
            children,
        })
    }
}

/// PostgreSQL tablespace attributes available to static analysis.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTablespaceAttributes {
    /// Whether the tablespace is supplied by the PostgreSQL builtin catalog.
    builtin: bool,
    /// The owner name or SQL session role keyword, if retained.
    owner: Option<String>,
    /// The server-side location supplied by CREATE TABLESPACE, if retained.
    location: Option<String>,
    /// Explicitly declared storage options.
    options: BTreeMap<String, String>,
}

impl DescribeTablespaceAttributes {
    /// Construct retained tablespace properties.
    #[must_use]
    pub const fn new(
        builtin: bool,
        owner: Option<String>,
        location: Option<String>,
        options: BTreeMap<String, String>,
    ) -> Self {
        Self {
            builtin,
            owner,
            location,
            options,
        }
    }
}
