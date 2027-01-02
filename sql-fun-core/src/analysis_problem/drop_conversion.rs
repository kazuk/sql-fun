use crate::analysis_problem::{AnalysisProblem, DiagnosticMessage};

/// A diagnostic emitted while planning PostgreSQL conversion removal.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropConversionProblem {
    /// A registered dependency blocks the removal.
    Dependency(String),
    /// The supplied target cannot name a local conversion.
    InvalidName(String),
}

impl DropConversionProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::Dependency(_) => "drop_conversion_dependency",
            Self::InvalidName(_) => "drop_conversion_invalid_name",
        }
    }
}

impl DiagnosticMessage for DropConversionProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::Dependency(name) => {
                format!("cannot drop conversion because {name} depends on it")
            }
            Self::InvalidName(reason) => format!("invalid DROP CONVERSION target: {reason}"),
        }
    }
}

impl AnalysisProblem {
    /// Report a dependency that blocks DROP CONVERSION.
    #[must_use]
    pub const fn drop_conversion_dependency(name: String) -> Self {
        Self::DropConversion(DropConversionProblem::Dependency(name))
    }

    /// Report an invalid DROP CONVERSION target name.
    #[must_use]
    pub const fn drop_conversion_invalid_name(reason: String) -> Self {
        Self::DropConversion(DropConversionProblem::InvalidName(reason))
    }
}
