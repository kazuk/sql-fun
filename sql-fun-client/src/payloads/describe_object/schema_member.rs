use crate::payloads::{DescribeDefinition, DescribeMetadata};

macro_rules! schema_member_definition {
    ($definition:ident, $attributes:ident, $variant:ident, $description:literal) => {
        #[doc = $description]
        #[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
        #[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
        pub struct $definition {
            /// Retained object attributes.
            attributes: DescribeMetadata<$attributes>,
            /// This object has no child definitions.
            children: DescribeMetadata<()>,
        }

        #[doc = $description]
        #[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
        #[derive(Clone, ::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
        pub struct $attributes {
            /// Qualified name components in catalog order.
            name: Vec<String>,
        }

        impl $attributes {
            /// Construct attributes from the effective qualified name.
            #[must_use]
            pub const fn new(name: Vec<String>) -> Self {
                Self { name }
            }
        }

        impl From<(DescribeMetadata<$attributes>, DescribeMetadata<()>)> for DescribeDefinition {
            fn from(
                (attributes, children): (DescribeMetadata<$attributes>, DescribeMetadata<()>),
            ) -> Self {
                Self::$variant($definition {
                    attributes,
                    children,
                })
            }
        }
    };
}

schema_member_definition!(
    DescribeCollationDefinition,
    DescribeCollationAttributes,
    Collation,
    "A PostgreSQL collation."
);
schema_member_definition!(
    DescribeConversionDefinition,
    DescribeConversionAttributes,
    Conversion,
    "A PostgreSQL encoding conversion."
);
schema_member_definition!(
    DescribeTextSearchParserDefinition,
    DescribeTextSearchParserAttributes,
    TextSearchParser,
    "A PostgreSQL text search parser."
);
schema_member_definition!(
    DescribeTextSearchConfigurationDefinition,
    DescribeTextSearchConfigurationAttributes,
    TextSearchConfiguration,
    "A PostgreSQL text search configuration."
);
