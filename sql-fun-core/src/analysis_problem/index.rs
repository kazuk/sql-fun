use std::fmt::Write;

use crate::analysis_problem::{DiagnosticMetadata, DiagnosticSeverity, FullName};

/// Classification of an index diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum IndexProblemKind {
    /// No relation occupies the requested name.
    MissingTarget,
    /// Exclusion operator is not a search member of the operator family.
    ExclusionFamily,
    /// Exclusion operator must be commutative.
    ExclusionCommutator,
    /// No compatible boolean exclusion operator for element type.
    ExclusionOperator,
    /// No compatible operator class for exclusion element.
    ExclusionClass,
    /// Cannot determine exclusion support for access method.
    UnknownExclusionMethod,
    /// Access method does not support exclusion constraints.
    ExclusionMethod,
    /// The visible relation is not an index.
    WrongKind,
    /// The visible relation cannot be indexed.
    InvalidCreateTarget,
    /// An option namespace is not accepted by `PostgreSQL`.
    InvalidNamespace,
    /// A storage parameter is not supported by the access method.
    UnknownParameter,
    /// A SET list repeats a parameter.
    DuplicateParameter,
    /// A storage value has the wrong type or range.
    InvalidValue,
    /// The index named by CLUSTER ON belongs to a different relation.
    ClusterOnWrongTable,
    /// ADD CONSTRAINT USING INDEX cannot adopt the specified index.
    IneligibleConstraintIndex,
    /// A RESET parameter supplies a value.
    ResetValue,
    /// The column ordinal is outside the index layout.
    InvalidColumn,
    /// An expression or column is prohibited in an index definition.
    InvalidExpression,
    /// An ordinary key column cannot have index statistics.
    NonExpressionColumn,
    /// An included column cannot have index statistics.
    IncludedColumn,
    /// A statistics target is below -1.
    StatisticsTooLow,
    /// `PostgreSQL` lowers a statistics target above 10000 to 10000.
    StatisticsClamped,
    /// ALTER INDEX RENAME names another relation kind.
    RenameKindMismatch,
}
impl IndexProblemKind {
    /// Classify: missing target.
    #[must_use]
    pub const fn missing_target() -> Self {
        Self::MissingTarget
    }
    /// Classify: wrong kind.
    #[must_use]
    pub const fn wrong_kind() -> Self {
        Self::WrongKind
    }
    /// Classify: ineligible CREATE INDEX target.
    #[must_use]
    pub const fn invalid_create_target() -> Self {
        Self::InvalidCreateTarget
    }
    /// Classify: invalid namespace.
    #[must_use]
    pub const fn invalid_namespace() -> Self {
        Self::InvalidNamespace
    }
    /// Classify: unknown parameter.
    #[must_use]
    pub const fn unknown_parameter() -> Self {
        Self::UnknownParameter
    }
    /// Classify: duplicate parameter.
    #[must_use]
    pub const fn duplicate_parameter() -> Self {
        Self::DuplicateParameter
    }
    /// Classify: invalid value.
    #[must_use]
    pub const fn invalid_value() -> Self {
        Self::InvalidValue
    }
    /// Classify: RESET parameter supplies a value.
    #[must_use]
    pub const fn reset_value() -> Self {
        Self::ResetValue
    }
    /// Classify: invalid column.
    #[must_use]
    pub const fn invalid_column() -> Self {
        Self::InvalidColumn
    }
    /// Classify: non expression column.
    #[must_use]
    pub const fn non_expression_column() -> Self {
        Self::NonExpressionColumn
    }
    /// Classify: included column.
    #[must_use]
    pub const fn included_column() -> Self {
        Self::IncludedColumn
    }
    /// Classify: statistics too low.
    #[must_use]
    pub const fn statistics_too_low() -> Self {
        Self::StatisticsTooLow
    }
    /// Classify: statistics clamped.
    #[must_use]
    pub const fn statistics_clamped() -> Self {
        Self::StatisticsClamped
    }
    /// Diagnostic is warning.
    #[must_use]
    pub const fn is_warning(self) -> bool {
        matches!(self, Self::StatisticsClamped | Self::RenameKindMismatch)
    }
    #[expect(
        clippy::match_same_arms,
        reason = "the diagnostic reference checker reads one variant per arm"
    )]
    const fn code(self) -> &'static str {
        match self {
            Self::MissingTarget => "index_invalid_alteration",
            Self::WrongKind => "index_invalid_alteration",
            Self::InvalidCreateTarget => "index_invalid_create_target",
            Self::InvalidNamespace => "index_invalid_alteration",
            Self::UnknownParameter => "index_invalid_alteration",
            Self::DuplicateParameter => "index_invalid_alteration",
            Self::InvalidValue => "index_invalid_alteration",
            Self::ClusterOnWrongTable => "index_invalid_alteration",
            Self::IneligibleConstraintIndex => "index_invalid_alteration",
            Self::ResetValue => "index_invalid_alteration",
            Self::InvalidColumn => "index_invalid_alteration",
            Self::InvalidExpression => "index_invalid_expression",
            Self::ExclusionFamily => "exclusion_family",
            Self::ExclusionCommutator => "exclusion_commutator",
            Self::ExclusionOperator => "exclusion_operator",
            Self::ExclusionClass => "exclusion_class",
            Self::UnknownExclusionMethod => "exclusion_unknown_method",
            Self::ExclusionMethod => "exclusion_method",
            Self::NonExpressionColumn => "index_invalid_alteration",
            Self::IncludedColumn => "index_invalid_alteration",
            Self::StatisticsTooLow => "index_invalid_alteration",
            Self::StatisticsClamped => "index_statistics_clamped",
            Self::RenameKindMismatch => "index_rename_kind_mismatch",
        }
    }
    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::MissingTarget => "index does not exist",
            Self::WrongKind => "relation is not an index",
            Self::RenameKindMismatch => "ALTER INDEX RENAME targets a non-index relation",
            Self::InvalidCreateTarget => "cannot create an index on this relation kind",
            Self::InvalidNamespace => "unrecognized index parameter namespace",
            Self::UnknownParameter => "unrecognized index storage parameter",
            Self::DuplicateParameter => "index parameter specified more than once",
            Self::InvalidValue => "invalid index storage parameter value",
            Self::ClusterOnWrongTable => "CLUSTER ON index belongs to a different table",
            Self::IneligibleConstraintIndex => "cannot add a constraint using this index",
            Self::ResetValue => "RESET must not include values for parameters",
            Self::InvalidExpression => "index definition uses a prohibited column or expression",
            Self::ExclusionFamily => {
                "exclusion operator is not a search member of the operator family"
            }
            Self::ExclusionCommutator => "exclusion operator must be commutative",
            Self::ExclusionOperator => "no compatible boolean exclusion operator for element type",
            Self::ExclusionClass => "no compatible operator class for exclusion element",
            Self::UnknownExclusionMethod => "cannot determine exclusion support for access method",
            Self::ExclusionMethod => "access method does not support exclusion constraints",
            Self::InvalidColumn => "index column number is out of range",
            Self::NonExpressionColumn => "cannot alter statistics on a non-expression index column",
            Self::IncludedColumn => "cannot alter statistics on an included index column",
            Self::StatisticsTooLow => "statistics target is below -1",
            Self::StatisticsClamped => "lowering statistics target to 10000",
        }
    }
}

/// Structured index diagnostic, retained independently of diagnostic delivery.
#[derive(Clone, Debug, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct IndexProblem {
    target: FullName,
    kind: IndexProblemKind,
    parameter: Option<String>,
    value: Option<String>,
    column: Option<i32>,
}
impl IndexProblem {
    /// Diagnostic target.
    #[must_use]
    pub fn target(target: impl Into<FullName>, kind: IndexProblemKind) -> Self {
        Self {
            target: target.into(),
            kind,
            parameter: None,
            value: None,
            column: None,
        }
    }
    /// Report the resolved relation kind for an ALTER INDEX rename.
    #[must_use]
    pub fn rename_kind_mismatch(target: impl Into<FullName>, actual: &str) -> Self {
        let mut problem = Self::target(target, IndexProblemKind::RenameKindMismatch);
        problem.value = Some(actual.to_owned());
        problem
    }
    /// Diagnostic parameter.
    #[must_use]
    pub fn parameter(
        target: impl Into<FullName>,
        kind: IndexProblemKind,
        name: &str,
        value: Option<&str>,
    ) -> Self {
        let mut problem = Self::target(target, kind);
        problem.parameter = Some(name.to_owned());
        problem.value = value.map(str::to_owned);
        problem
    }
    /// Diagnostic statistics.
    #[must_use]
    pub fn statistics(
        target: impl Into<FullName>,
        kind: IndexProblemKind,
        column: i32,
        value: i32,
    ) -> Self {
        let mut problem = Self::target(target, kind);
        problem.column = Some(column);
        problem.value = Some(value.to_string());
        problem
    }
    /// Index or visible relation identity associated with this diagnostic.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.target
    }
    /// Semantic diagnostic classification.
    #[must_use]
    pub const fn kind(&self) -> IndexProblemKind {
        self.kind
    }
    /// Rejected storage parameter, including its namespace when specified.
    #[must_use]
    pub fn parameter_name(&self) -> Option<&str> {
        self.parameter.as_deref()
    }
    /// Requested value before validation or clamping, or the resolved rename target kind.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }
    /// Requested one-based index column ordinal.
    #[must_use]
    pub const fn column(&self) -> Option<i32> {
        self.column
    }
    /// Whether this diagnostic permits application.
    #[must_use]
    pub const fn is_warning(&self) -> bool {
        self.kind.is_warning()
    }
    /// Diagnostic code.
    pub(super) const fn code(&self) -> &'static str {
        self.kind.code()
    }
    /// Diagnostic severity.
    pub(super) const fn severity(&self) -> DiagnosticSeverity {
        if self.is_warning() {
            DiagnosticSeverity::Warning
        } else {
            DiagnosticSeverity::Error
        }
    }
    /// Diagnostic presentation data.
    pub(super) fn render_metadata(&self) -> DiagnosticMetadata {
        let mut message = format!("{}: {}", self.target, self.kind.message());
        if let Some(parameter) = &self.parameter {
            let _ = write!(message, " ({parameter})");
        }
        if let Some(column) = self.column {
            let _ = write!(message, " (column {column})");
        }
        if let Some(value) = &self.value {
            let _ = write!(message, ": {value}");
        }
        DiagnosticMetadata::from(message)
    }
}
