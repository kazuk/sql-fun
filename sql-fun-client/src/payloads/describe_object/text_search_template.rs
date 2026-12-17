use crate::payloads::{DescribeDefinition, DescribeMetadata};

/// Typed definition of a text search template.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTextSearchTemplateDefinition {
    /// The retained text search template properties.
    attributes: DescribeMetadata<DescribeTextSearchTemplateAttributes>,
    /// A text search template has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeTextSearchTemplateAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeTextSearchTemplateAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::TextSearchTemplate(DescribeTextSearchTemplateDefinition {
            attributes,
            children,
        })
    }
}

/// Declared properties of a text search template.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTextSearchTemplateAttributes {
    /// Resolved INIT name components, or null when omitted.
    init: Option<Vec<String>>,
    /// Resolved LEXIZE name components.
    lexize: Vec<String>,
}

impl DescribeTextSearchTemplateAttributes {
    /// Construct the resolved callback names.
    #[must_use]
    pub const fn new(init: Option<Vec<String>>, lexize: Vec<String>) -> Self {
        Self { init, lexize }
    }
}
