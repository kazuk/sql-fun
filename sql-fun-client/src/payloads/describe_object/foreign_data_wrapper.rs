use crate::payloads::{DescribeDefinition, DescribeMetadata};

/// Typed definition of a foreign data wrapper.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeForeignDataWrapperDefinition {
    /// The retained wrapper properties.
    attributes: DescribeMetadata<DescribeForeignDataWrapperAttributes>,
    /// A foreign data wrapper has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeForeignDataWrapperAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeForeignDataWrapperAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::ForeignDataWrapper(DescribeForeignDataWrapperDefinition {
            attributes,
            children,
        })
    }
}

/// Routine clauses and options of a foreign data wrapper.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeForeignDataWrapperAttributes {
    /// Written callback name without routine lookup.
    handler: DescribeFdwRoutine,
    /// Resolved validator name.
    validator: DescribeFdwRoutine,
    /// Declared options in source order.
    options: Vec<DescribeFdwOption>,
}

impl DescribeForeignDataWrapperAttributes {
    /// Construct the retained wrapper attributes.
    #[must_use]
    pub const fn new(
        handler: DescribeFdwRoutine,
        validator: DescribeFdwRoutine,
        options: Vec<DescribeFdwOption>,
    ) -> Self {
        Self {
            handler,
            validator,
            options,
        }
    }
}

/// A wrapper routine clause.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", content = "components", rename_all = "snake_case")]
pub enum DescribeFdwRoutine {
    /// No clause was supplied.
    Omitted,
    /// Explicit NO HANDLER or NO VALIDATOR.
    ExplicitNone,
    /// Logical identifiers in qualification order.
    Named(Vec<String>),
}

impl DescribeFdwRoutine {
    /// Preserve the identifier components in qualification order.
    #[must_use]
    pub const fn named(components: Vec<String>) -> Self {
        Self::Named(components)
    }

    /// Represent an explicit NO HANDLER or NO VALIDATOR clause.
    #[must_use]
    pub const fn explicit_none() -> Self {
        Self::ExplicitNone
    }

    /// Represent an omitted routine clause.
    #[must_use]
    pub const fn omitted() -> Self {
        Self::Omitted
    }
}

/// One declared wrapper option.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeFdwOption {
    /// Logical option name.
    name: String,
    /// Literal option value.
    value: String,
}

impl DescribeFdwOption {
    /// Construct a name and value pair.
    #[must_use]
    pub const fn new(name: String, value: String) -> Self {
        Self { name, value }
    }
}
