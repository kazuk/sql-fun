use crate::payloads::{DescribeDefinition, DescribeMetadata};
use std::collections::BTreeMap;

/// Typed definition of a PostgreSQL tablespace.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTablespaceDefinition {
    attributes: DescribeMetadata<DescribeTablespaceAttributes>,
    children: DescribeMetadata<()>,
}

impl DescribeTablespaceDefinition {
    /// Construct the typed definition from retained metadata.
    #[must_use]
    pub const fn new(
        attributes: DescribeMetadata<DescribeTablespaceAttributes>,
        children: DescribeMetadata<()>,
    ) -> Self {
        Self {
            attributes,
            children,
        }
    }
}

impl From<DescribeTablespaceDefinition> for DescribeDefinition {
    fn from(definition: DescribeTablespaceDefinition) -> Self {
        Self::Tablespace(definition)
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
