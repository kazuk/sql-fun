use crate::analysis_problem::{DiagnosticMetadata, MinMaxProblem, TypeReference};

/// Invalid SQL/JSON or SQL/XML options and operands.
#[derive(Clone, Debug, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DocumentProblem {
    /// unnamed XML element or attribute must be a column reference.
    UnnamedXmlMember,
    /// JSON output encoding requires a bytea result type.
    OutputEncodingType,
    /// JSON output encoding must be UTF8.
    UnsupportedOutputEncoding,
    /// JSON input encoding requires a bytea operand.
    InputEncodingType,
    /// OMIT QUOTES cannot be used with a `JSON_QUERY` wrapper.
    QuotesWithWrapper,
    /// RETURNING format is only allowed for `JSON_QUERY`.
    ReturningFormat,
    /// JSON and `JSON_SCALAR` require a json or jsonb result type.
    ReturningJsonType,
    /// JSON path behavior is invalid for this operation.
    PathBehavior,
    /// JSON DEFAULT requires a constant, function, or operator expression.
    DefaultExpression,
    /// JSON DEFAULT cannot reference a column.
    DefaultColumn,
    /// JSON DEFAULT cannot use aggregate, window, or set-returning functions.
    DefaultFunction,
    /// `JSON_TABLE` needs a literal string in a path declaration.
    TablePathConstant,
    /// A `JSON_TABLE` declaration repeats a path or column name.
    TableDuplicateName(String),
    /// One `JSON_TABLE` path declares multiple ordinality columns.
    TableDuplicateOrdinality,
    /// A `JSON_TABLE` alias names more columns than the source exposes.
    TableAliasWidth,
    /// An XML operand cannot be assigned to its required type.
    XmlOperandType,
    /// An XML scalar operand returns a set.
    XmlSetOperand,
    /// XMLTABLE declares the same column name twice.
    XmlTableDuplicateColumn(String),
    /// XMLTABLE declares the same namespace prefix twice.
    XmlTableDuplicateNamespace(String),
    /// XMLTABLE declares more than one DEFAULT namespace.
    XmlTableDuplicateDefaultNamespace,
    /// XMLTABLE declares more than one ordinality column.
    XmlTableDuplicateOrdinality,
    /// An XMLTABLE column is declared SETOF.
    XmlTableSetOfColumn,
    /// XMLTABLE has more positional aliases than declared columns.
    XmlTableAliasWidth,
}
impl DocumentProblem {
    fn message(&self) -> String {
        if let Self::TableDuplicateName(name) = self {
            return format!("duplicate JSON_TABLE column or path name: {name}");
        }
        if let Self::XmlTableDuplicateColumn(name) = self {
            return format!("duplicate XMLTABLE column name: {name}");
        }
        if let Self::XmlTableDuplicateNamespace(name) = self {
            return format!("duplicate XMLTABLE namespace name: {name}");
        }
        match self {
            Self::XmlTableDuplicateColumn(_) => "duplicate XMLTABLE column name",
            Self::XmlTableDuplicateNamespace(_) => "duplicate XMLTABLE namespace name",
            Self::XmlTableDuplicateDefaultNamespace => "only one default namespace is allowed",
            Self::XmlTableDuplicateOrdinality => {
                "only one FOR ORDINALITY column is allowed in XMLTABLE"
            }
            Self::XmlTableSetOfColumn => "XMLTABLE columns cannot be declared SETOF",
            Self::XmlTableAliasWidth => "XMLTABLE has more column aliases than result columns",
            Self::TablePathConstant => "JSON_TABLE path specifications require string constants",
            Self::TableDuplicateName(_) => "duplicate JSON_TABLE column or path name",
            Self::TableDuplicateOrdinality => {
                "only one FOR ORDINALITY column is allowed per JSON_TABLE path"
            }
            Self::TableAliasWidth => "JSON_TABLE has more column aliases than result columns",
            Self::XmlOperandType => "XML operand cannot be assigned to the required type",
            Self::XmlSetOperand => "XML scalar operand cannot return a set",
            Self::UnnamedXmlMember => "unnamed XML element or attribute must be a column reference",
            Self::OutputEncodingType => "JSON output encoding requires a bytea result type",
            Self::UnsupportedOutputEncoding => "JSON output encoding must be UTF8",
            Self::InputEncodingType => "JSON input encoding requires a bytea operand",
            Self::QuotesWithWrapper => "OMIT QUOTES cannot be used with a JSON_QUERY wrapper",
            Self::ReturningJsonType => "JSON and JSON_SCALAR require a json or jsonb result type",
            Self::ReturningFormat => "RETURNING format is only allowed for JSON_QUERY",
            Self::PathBehavior => "JSON path behavior is invalid for this operation",
            Self::DefaultExpression => {
                "JSON DEFAULT requires a constant, function, or operator expression"
            }
            Self::DefaultColumn => "JSON DEFAULT cannot reference a column",
            Self::DefaultFunction => {
                "JSON DEFAULT cannot use aggregate, window, or set-returning functions"
            }
        }
        .to_owned()
    }
}

/// Structured violations in SELECT clauses, distinct from retained name bindings.
#[derive(Clone, Debug, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum QueryProblem {
    /// A binary operation has unequal operand widths.
    SetWidth(SetWidthProblem),
    /// A positional result has no legal common type.
    SetType(SetTypeProblem),
    /// An internal list or dialect-specific row value cannot be consumed as a scalar.
    ScalarValueRequired,
    /// A SELECT predicate operand cannot be implicitly converted to boolean.
    PredicateType(PredicateTypeProblem),
    /// A document expression violates a static SQL requirement.
    InvalidDocument(DocumentProblem),
    /// A window aggregate supplies an internal ordering clause.
    WindowAggregateOrder,
    /// The database qualifier does not identify a configured database.
    UnknownDatabase(String),
    /// Cross-database column reference is not supported.
    ColumnCrossDatabase(String),
    /// Column qualification is invalid for the selected dialect.
    ColumnQualificationInvalid(String),
    /// A lateral reference targets the left input of a right or full join.
    ColumnLateralReference(String),
    /// Visible source not found for column reference.
    ColumnSourceNotFound(String),
    /// Ambiguous visible source for column reference.
    ColumnSourceAmbiguous(String),
    /// GROUPING argument does not match a grouping expression of its owner.
    GroupingArgumentNotGrouped,
    /// GROUPING is not allowed in this expression context.
    InvalidGroupingPlacement(String),
    /// GROUPING accepts at most 31 arguments.
    TooManyGroupingArguments,

    /// A WITH body violates data-modifying or SELECT INTO placement rules.
    InvalidCtePlacement,
    /// A recursive WITH definition violates scope, shape or output rules.
    InvalidRecursiveCte(String),
    /// A WINDOW declaration repeats an existing definition name.
    DuplicateWindowDefinition(String),
    /// A clause name has no applicable definition.
    ReferenceNotFound(String),
    /// A clause name identifies more than one applicable definition.
    AmbiguousReference(String),
    /// An ORDER/GROUP BY ordinal is outside the output list.
    PositionOutOfRange(i64),
    /// A compound ORDER BY expression does not identify an output column.
    InvalidCompoundOrder,
    /// The selected operator cannot sort the key.
    InvalidOrderingOperator(String),
    /// A row expansion target does not have a composite type.
    StarProjectionRequiresCompositeType,
    /// Row expansion appears outside a projection target.
    InvalidStarProjectionPlacement,
    /// SQLite RAISE appears outside a trigger program.
    InvalidRaisePlacement,
}

/// A rejected SELECT predicate's clause and resolved operand type.
#[derive(Clone, Debug, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct PredicateTypeProblem {
    clause: String,
    operand: TypeReference,
}

/// Operand shape retained for a rejected set operation.
#[derive(Clone, Debug, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct SetWidthProblem {
    operation: String,
    left: usize,
    right: usize,
}

/// Common-type failure retained with its positional output identity.
#[derive(Clone, Debug, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct SetTypeProblem {
    operation: String,
    column: usize,
    problem: MinMaxProblem,
}

impl QueryProblem {
    /// Report unequal operand column counts.
    #[must_use]
    pub fn set_width(operation: &str, left: usize, right: usize) -> Self {
        Self::SetWidth(SetWidthProblem {
            operation: operation.to_owned(),
            left,
            right,
        })
    }
    /// Report a column's common-type failure without discarding its cause.
    #[must_use]
    pub fn set_type(operation: &str, column: usize, problem: &MinMaxProblem) -> Self {
        Self::SetType(SetTypeProblem {
            operation: operation.to_owned(),
            column,
            problem: problem.clone(),
        })
    }

    /// Reports a non-scalar expression operand.
    #[must_use]
    pub const fn scalar_value_required() -> Self {
        Self::ScalarValueRequired
    }

    /// Reports a SELECT predicate operand that cannot be used as boolean.
    #[must_use]
    pub fn predicate_type(clause: &str, operand: impl Into<TypeReference>) -> Self {
        Self::PredicateType(PredicateTypeProblem {
            clause: clause.to_owned(),
            operand: operand.into(),
        })
    }

    /// The database qualifier does not identify a configured database.
    #[must_use]
    pub fn unknown_database(reference: &str) -> Self {
        Self::UnknownDatabase(reference.to_owned())
    }
    /// Cross-database column reference is not supported.
    #[must_use]
    pub fn column_cross_database(reference: &str) -> Self {
        Self::ColumnCrossDatabase(reference.to_owned())
    }
    /// Column qualification is invalid for the selected dialect.
    #[must_use]
    pub fn column_qualification_invalid(reference: &str) -> Self {
        Self::ColumnQualificationInvalid(reference.to_owned())
    }
    /// Visible source not found for column reference.
    #[must_use]
    pub fn column_source_not_found(reference: &str) -> Self {
        Self::ColumnSourceNotFound(reference.to_owned())
    }
    /// Ambiguous visible source for column reference.
    #[must_use]
    pub fn column_source_ambiguous(reference: &str) -> Self {
        Self::ColumnSourceAmbiguous(reference.to_owned())
    }
    /// Diagnostic grouping argument not grouped.
    #[must_use]
    pub const fn grouping_argument_not_grouped() -> Self {
        Self::GroupingArgumentNotGrouped
    }
    /// Diagnostic invalid grouping placement.
    #[must_use]
    pub fn invalid_grouping_placement(placement: &str) -> Self {
        Self::InvalidGroupingPlacement(placement.to_owned())
    }
    /// Diagnostic too many grouping arguments.
    #[must_use]
    pub const fn too_many_grouping_arguments() -> Self {
        Self::TooManyGroupingArguments
    }

    /// Diagnostic invalid cte placement.
    #[must_use]
    pub const fn invalid_cte_placement() -> Self {
        Self::InvalidCtePlacement
    }
    /// Report an invalid recursive CTE definition.
    #[must_use]
    pub fn invalid_recursive_cte(message: &str) -> Self {
        Self::InvalidRecursiveCte(message.to_owned())
    }
    /// Diagnostic duplicate window definition.
    #[must_use]
    pub fn duplicate_window_definition(name: &str) -> Self {
        Self::DuplicateWindowDefinition(name.to_owned())
    }
    /// Diagnostic reference not found.
    #[must_use]
    pub fn reference_not_found(name: &str) -> Self {
        Self::ReferenceNotFound(name.to_owned())
    }
    /// Diagnostic ambiguous reference.
    #[must_use]
    pub fn ambiguous_reference(name: &str) -> Self {
        Self::AmbiguousReference(name.to_owned())
    }
    /// Diagnostic position out of range.
    #[must_use]
    pub const fn position_out_of_range(position: i64) -> Self {
        Self::PositionOutOfRange(position)
    }
    /// Diagnostic invalid compound order.
    #[must_use]
    pub const fn invalid_compound_order() -> Self {
        Self::InvalidCompoundOrder
    }
    /// The selected operator cannot sort the key.
    #[must_use]
    pub fn invalid_ordering_operator(name: &str) -> Self {
        Self::InvalidOrderingOperator(name.to_owned())
    }
    /// Diagnostic row expansion of a scalar value.
    #[must_use]
    pub const fn star_projection_requires_composite_type() -> Self {
        Self::StarProjectionRequiresCompositeType
    }
    /// Diagnostic row expansion outside a target list.
    #[must_use]
    pub const fn invalid_star_projection_placement() -> Self {
        Self::InvalidStarProjectionPlacement
    }
    /// Diagnostic SQLite RAISE outside a trigger program.
    #[must_use]
    pub const fn invalid_raise_placement() -> Self {
        Self::InvalidRaisePlacement
    }
    /// Diagnostic code.
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::SetWidth(_) => "query_set_column_count",
            Self::SetType(_) => "query_set_column_type",
            Self::ScalarValueRequired => "query_scalar_value_required",
            Self::PredicateType(_) => "query_predicate_type",
            Self::InvalidDocument(_) => "query_invalid_document",
            Self::WindowAggregateOrder => "query_window_aggregate_order",
            Self::UnknownDatabase(_) => "unknown_database",
            Self::ColumnCrossDatabase(_) => "column_cross_database",
            Self::ColumnLateralReference(_) => "column_lateral_reference",
            Self::ColumnQualificationInvalid(_) => "column_qualification_invalid",
            Self::ColumnSourceNotFound(_) => "column_source_not_found",
            Self::ColumnSourceAmbiguous(_) => "column_source_ambiguous",
            Self::GroupingArgumentNotGrouped => "query_grouping_argument_not_grouped",
            Self::InvalidGroupingPlacement(_) => "query_invalid_grouping_placement",
            Self::TooManyGroupingArguments => "query_too_many_grouping_arguments",
            Self::InvalidCtePlacement => "query_invalid_cte_placement",
            Self::InvalidRecursiveCte(_) => "query_invalid_recursive_cte",
            Self::DuplicateWindowDefinition(_) => "query_duplicate_window_definition",
            Self::ReferenceNotFound(_) => "query_reference_not_found",
            Self::AmbiguousReference(_) => "query_reference_ambiguous",
            Self::PositionOutOfRange(_) => "query_position_out_of_range",
            Self::InvalidOrderingOperator(_) => "query_invalid_ordering_operator",
            Self::InvalidCompoundOrder => "query_invalid_compound_order",
            Self::StarProjectionRequiresCompositeType => {
                "query_star_projection_requires_composite_type"
            }
            Self::InvalidStarProjectionPlacement => "query_invalid_star_projection_placement",
            Self::InvalidRaisePlacement => "query_invalid_raise_placement",
        }
    }
    /// Diagnostic presentation data.
    pub(super) fn render_metadata(&self) -> DiagnosticMetadata {
        let message = match self {
            Self::SetWidth(problem) => format!("{} requires equal column counts (left {}, right {})", problem.operation, problem.left, problem.right),
            Self::SetType(problem) => format!("{} column {}: {}", problem.operation, problem.column, problem.problem.message_for(&problem.operation)),
            Self::ScalarValueRequired => "expression requires a scalar value".to_owned(),
            Self::PredicateType(problem) => format!("argument of {} must be type boolean, not {}", problem.clause, problem.operand),
            Self::InvalidDocument(problem) => problem.message(),
            Self::WindowAggregateOrder => "aggregate ORDER BY is not supported in window calls".to_owned(),
            Self::UnknownDatabase(reference) => format!("unknown database in reference: {reference}"),
            Self::ColumnCrossDatabase(reference) => format!("cross-database column reference is not supported: {reference}"),
            Self::ColumnLateralReference(reference) => format!("lateral reference to {reference} requires an inner or left join"),
            Self::ColumnQualificationInvalid(reference) => format!("column qualification is invalid for the selected dialect: {reference}"),
            Self::ColumnSourceNotFound(reference) => format!("visible source not found for column reference: {reference}"),
            Self::ColumnSourceAmbiguous(reference) => format!("ambiguous visible source for column reference: {reference}"),

            Self::GroupingArgumentNotGrouped => "arguments to GROUPING must be grouping expressions of the associated query level".to_owned(),
            Self::InvalidGroupingPlacement(placement) => format!("grouping operations are not allowed in {placement}"),
            Self::TooManyGroupingArguments => "GROUPING must have fewer than 32 arguments".to_owned(),
            Self::InvalidCtePlacement => "data-modifying WITH must be at the top level; nested WITH bodies cannot contain modifying WITH or SELECT INTO".to_owned(),
            Self::InvalidRecursiveCte(message) => message.clone(),
            Self::DuplicateWindowDefinition(name) => format!("duplicate window definition: {name}"),
            Self::ReferenceNotFound(name) => format!("clause reference not found: {name}"),
            Self::AmbiguousReference(name) => format!("ambiguous clause reference: {name}"),
            Self::PositionOutOfRange(position) => {
                format!("ORDER/GROUP BY position {position} is outside the select list")
            }
            Self::InvalidOrderingOperator(name) => format!(
                "operator {name} is not a valid ordering operator. Use a less-than or greater-than member of a B-tree operator family."
            ),
            Self::InvalidCompoundOrder => {
                "compound ORDER BY must refer to a result column".to_owned()
            }
            Self::StarProjectionRequiresCompositeType => {
                "row expansion requires a composite value".to_owned()
            }
            Self::InvalidStarProjectionPlacement => {
                "row expansion is only valid in a projection target".to_owned()
            }
            Self::InvalidRaisePlacement => {
                "RAISE() may only be used within a SQLite trigger program".to_owned()
            }
        };
        DiagnosticMetadata::from(message)
    }
}
