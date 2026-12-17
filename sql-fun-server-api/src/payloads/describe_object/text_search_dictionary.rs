use crate::payloads::{DescribeDefinition, DescribeMetadata};

/// Typed definition of a text search dictionary.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTextSearchDictionaryDefinition {
    /// The retained text search dictionary properties.
    attributes: DescribeMetadata<DescribeTextSearchDictionaryAttributes>,
    /// A text search dictionary has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeTextSearchDictionaryAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeTextSearchDictionaryAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::TextSearchDictionary(DescribeTextSearchDictionaryDefinition {
            attributes,
            children,
        })
    }
}

/// Declared properties of a text search dictionary.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTextSearchDictionaryAttributes {
    /// Resolved template name components.
    template: Vec<String>,
    /// Dictionary options are not retained by the catalog.
    options: DescribeMetadata<()>,
}

impl DescribeTextSearchDictionaryAttributes {
    /// Describe the retained template association.
    #[must_use]
    pub const fn new(template: Vec<String>) -> Self {
        Self {
            template,
            options: DescribeMetadata::NotRetained,
        }
    }
}
