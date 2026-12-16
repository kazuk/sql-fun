use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribeReference, DescribeTypeReference,
};

/// Typed definition of an operator.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorDefinition {
    /// The retained subset of the operator's properties.
    attributes: DescribeMetadata<DescribeOperatorAttributes>,
    /// An operator has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeOperatorAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeOperatorAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::Operator(DescribeOperatorDefinition {
            attributes,
            children,
        })
    }
}

/// Retained operator signature and behavior.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorAttributes {
    /// Qualified operator name.
    qualified_name: String,
    /// Left operand, absent for prefix operators.
    left: Option<DescribeTypeReference>,
    /// Right operand, absent for postfix operators.
    right: Option<DescribeTypeReference>,
    /// Result type.
    result_type: DescribeTypeReference,
    /// Strictness used by analysis.
    strict: bool,
    /// Planner settings when retained.
    settings: Option<Box<DescribeOperatorSettings>>,
}
impl DescribeOperatorAttributes {
    /// Construct the retained operator attributes.
    #[must_use]
    pub const fn new(
        qualified_name: String,
        left: Option<DescribeTypeReference>,
        right: Option<DescribeTypeReference>,
        result_type: DescribeTypeReference,
        strict: bool,
        settings: Option<Box<DescribeOperatorSettings>>,
    ) -> Self {
        Self {
            qualified_name,
            left,
            right,
            result_type,
            strict,
            settings,
        }
    }
}

/// Planner metadata for one overload.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorSettings {
    /// Operator with exchanged operands.
    commutator: DescribeMetadata<DescribeReference>,
    /// Operator with opposite truth value.
    negator: DescribeMetadata<DescribeReference>,
    /// Restriction selectivity estimator.
    restriction: DescribeMetadata<DescribeOperatorEstimator>,
    /// Join selectivity estimator.
    join: DescribeMetadata<DescribeOperatorEstimator>,
    /// Hash join flag when known.
    hashes: Option<bool>,
    /// Merge join flag when known.
    merges: Option<bool>,
}
impl DescribeOperatorSettings {
    /// Construct the retained operator settings.
    #[must_use]
    pub const fn new(
        commutator: DescribeMetadata<DescribeReference>,
        negator: DescribeMetadata<DescribeReference>,
        restriction: DescribeMetadata<DescribeOperatorEstimator>,
        join: DescribeMetadata<DescribeOperatorEstimator>,
        hashes: Option<bool>,
        merges: Option<bool>,
    ) -> Self {
        Self {
            commutator,
            negator,
            restriction,
            join,
            hashes,
            merges,
        }
    }
}

/// Estimator name with optional catalog arity.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeOperatorEstimator {
    /// Ordered name components.
    name: Vec<String>,
    /// Argument count when retained.
    arity: Option<usize>,
}
impl DescribeOperatorEstimator {
    /// Construct the retained operator estimator.
    #[must_use]
    pub const fn new(name: Vec<String>, arity: Option<usize>) -> Self {
        Self { name, arity }
    }
}
