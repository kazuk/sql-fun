use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration};

/// Typed definition of a sequence.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeSequenceDefinition {
    /// The retained subset of the sequence's properties.
    attributes: DescribeMetadata<DescribeSequenceAttributes>,
    /// A sequence has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeSequenceAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeSequenceAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::Sequence(DescribeSequenceDefinition {
            attributes,
            children,
        })
    }
}

/// Retained sequence properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeSequenceAttributes {
    /// Whether the sequence was declared temporary.
    temporary: bool,
    /// Retained role owner, when available.
    owner: Option<String>,
    /// Retained privilege declarations in statement order.
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
}

impl DescribeSequenceAttributes {
    /// Construct the retained sequence properties.
    #[must_use]
    pub const fn new(
        temporary: bool,
        owner: Option<String>,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    ) -> Self {
        Self {
            temporary,
            owner,
            privilege_declarations,
        }
    }
}
