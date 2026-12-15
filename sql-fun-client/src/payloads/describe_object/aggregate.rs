use crate::payloads::{
    DescribeDefinition, DescribeFunctionParallelSafety, DescribeFunctionParameter,
    DescribeMetadata, DescribePrivilegeDeclaration, DescribeTypeReference,
};

/// Typed definition of an aggregate.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeAggregateDefinition {
    /// The retained subset of the aggregate's properties.
    attributes: DescribeMetadata<DescribeAggregateAttributes>,
    /// Parameters in declaration order, including variadic inputs.
    children: DescribeMetadata<Vec<DescribeFunctionParameter>>,
}

impl
    From<(
        DescribeMetadata<DescribeAggregateAttributes>,
        DescribeMetadata<Vec<DescribeFunctionParameter>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeAggregateAttributes>,
            DescribeMetadata<Vec<DescribeFunctionParameter>>,
        ),
    ) -> Self {
        Self::Aggregate(DescribeAggregateDefinition {
            attributes,
            children,
        })
    }
}

/// Retained aggregate attributes.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeAggregateAttributes {
    /// Qualified aggregate name.
    qualified_name: String,
    /// Result of this overload.
    return_type: Option<DescribeTypeReference>,
    /// Recorded parallel safety.
    parallel_safety: Option<DescribeFunctionParallelSafety>,
    /// Recorded owner.
    owner: Option<String>,
    /// Privileges in declaration order.
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    /// Bindings for the implementation, when retained.
    support: DescribeMetadata<DescribeAggregateSupport>,
}
impl DescribeAggregateAttributes {
    /// Construct retained aggregate attributes.
    #[must_use]
    pub const fn new(
        qualified_name: String,
        return_type: Option<DescribeTypeReference>,
        parallel_safety: Option<DescribeFunctionParallelSafety>,
        owner: Option<String>,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
        support: DescribeMetadata<DescribeAggregateSupport>,
    ) -> Self {
        Self {
            qualified_name,
            return_type,
            parallel_safety,
            owner,
            privilege_declarations,
            support,
        }
    }
}
/// Retained aggregate support.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeAggregateSupport {
    /// Transition state type.
    state_type: Option<DescribeTypeReference>,
    /// Transition function resource ID.
    transition: Option<String>,
    /// Final function resource ID.
    final_function: Option<String>,
    /// Combine function resource ID.
    combine: Option<String>,
    /// Recorded sort operator name.
    sort_operator: Option<String>,
}
impl DescribeAggregateSupport {
    /// Construct retained aggregate support.
    #[must_use]
    pub const fn new(
        state_type: Option<DescribeTypeReference>,
        transition: Option<String>,
        final_function: Option<String>,
        combine: Option<String>,
        sort_operator: Option<String>,
    ) -> Self {
        Self {
            state_type,
            transition,
            final_function,
            combine,
            sort_operator,
        }
    }
}
