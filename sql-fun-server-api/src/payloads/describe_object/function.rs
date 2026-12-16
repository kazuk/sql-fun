use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration, DescribeTypeReference,
};

/// Typed definition of a procedure.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeProcedureDefinition {
    /// The retained subset of the procedure's properties.
    attributes: DescribeMetadata<DescribeProcedureAttributes>,
    /// Parameters in declaration order.
    children: DescribeMetadata<Vec<DescribeFunctionParameter>>,
}

impl
    From<(
        DescribeMetadata<DescribeProcedureAttributes>,
        DescribeMetadata<Vec<DescribeFunctionParameter>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeProcedureAttributes>,
            DescribeMetadata<Vec<DescribeFunctionParameter>>,
        ),
    ) -> Self {
        Self::Procedure(DescribeProcedureDefinition {
            attributes,
            children,
        })
    }
}

/// Retained properties of an exact procedure declaration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeProcedureAttributes {
    /// Qualified catalog name.
    qualified_name: String,
    /// Resolved implementation language.
    language: Option<String>,
    /// Retained owner.
    owner: Option<String>,
    /// Privilege declarations in statement order.
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
}

impl DescribeProcedureAttributes {
    /// Construct a procedure description from retained catalog properties.
    #[must_use]
    pub const fn new(
        qualified_name: String,
        language: Option<String>,
        owner: Option<String>,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    ) -> Self {
        Self {
            qualified_name,
            language,
            owner,
            privilege_declarations,
        }
    }
}

/// Typed definition of a function.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeFunctionDefinition {
    /// The retained subset of the function's properties.
    attributes: DescribeMetadata<DescribeFunctionAttributes>,
    /// Parameters in declaration order, including output columns.
    children: DescribeMetadata<Vec<DescribeFunctionParameter>>,
}

impl
    From<(
        DescribeMetadata<DescribeFunctionAttributes>,
        DescribeMetadata<Vec<DescribeFunctionParameter>>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeFunctionAttributes>,
            DescribeMetadata<Vec<DescribeFunctionParameter>>,
        ),
    ) -> Self {
        Self::Function(DescribeFunctionDefinition {
            attributes,
            children,
        })
    }
}

/// Retained function attributes.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeFunctionAttributes {
    /// Catalog name of the selected function.
    qualified_name: String,
    /// Retained result type, if available.
    return_type: Option<DescribeTypeReference>,
    /// Ordered result columns, when retained.
    result_columns: Option<Vec<DescribeFunctionColumn>>,
    /// Strictness flag used by analysis.
    is_strict: bool,
    /// Non-null result flag used by analysis.
    returns_not_null: bool,
    /// Catalog set-returning flag or retained table result.
    returns_set: bool,
    /// Retained volatility.
    volatility: Option<DescribeFunctionVolatility>,
    /// Retained parallel safety.
    parallel_safety: Option<DescribeFunctionParallelSafety>,
    /// Resolved implementation language.
    language: Option<String>,
    /// Retained owner.
    owner: Option<String>,
    /// Privilege declarations in statement order.
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
}
impl DescribeFunctionAttributes {
    /// Construct the retained metadata.
    #[must_use]
    #[expect(
        clippy::too_many_arguments,
        reason = "Typed function attributes follow the wire schema"
    )]
    pub const fn new(
        qualified_name: String,
        return_type: Option<DescribeTypeReference>,
        result_columns: Option<Vec<DescribeFunctionColumn>>,
        is_strict: bool,
        returns_not_null: bool,
        returns_set: bool,
        volatility: Option<DescribeFunctionVolatility>,
        parallel_safety: Option<DescribeFunctionParallelSafety>,
        language: Option<String>,
        owner: Option<String>,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    ) -> Self {
        Self {
            qualified_name,
            return_type,
            result_columns,
            is_strict,
            returns_not_null,
            returns_set,
            volatility,
            parallel_safety,
            language,
            owner,
            privilege_declarations,
        }
    }
}
/// Retained function parameter.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeFunctionParameter {
    /// Retained parameter name.
    name: Option<String>,
    /// Parameter mode.
    mode: DescribeFunctionMode,
    /// Retained parameter type.
    data_type: Option<DescribeTypeReference>,
    /// Whether a default expression is retained.
    has_default: bool,
}
impl DescribeFunctionParameter {
    /// Construct the retained metadata.
    #[must_use]
    pub const fn new(
        name: Option<String>,
        mode: DescribeFunctionMode,
        data_type: Option<DescribeTypeReference>,
        has_default: bool,
    ) -> Self {
        Self {
            name,
            mode,
            data_type,
            has_default,
        }
    }
}
/// Function Mode.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeFunctionMode {
    /// SQL IN.
    In,
    /// SQL OUT.
    Out,
    /// SQL INOUT.
    InOut,
    /// SQL VARIADIC.
    Variadic,
    /// SQL TABLE.
    Table,
}
/// Function Volatility.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeFunctionVolatility {
    /// SQL VOLATILE.
    Volatile,
    /// SQL STABLE.
    Stable,
    /// SQL IMMUTABLE.
    Immutable,
}
/// Function parallel safety.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeFunctionParallelSafety {
    /// SQL SAFE.
    Safe,
    /// SQL RESTRICTED.
    Restricted,
    /// SQL UNSAFE.
    Unsafe,
}

/// A retained function result column.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeFunctionColumn {
    /// Column name when declared.
    name: Option<String>,
    /// Result column type when available.
    data_type: Option<DescribeTypeReference>,
}

impl DescribeFunctionColumn {
    /// Construct a result column.
    #[must_use]
    pub const fn new(name: Option<String>, data_type: Option<DescribeTypeReference>) -> Self {
        Self { name, data_type }
    }
}
