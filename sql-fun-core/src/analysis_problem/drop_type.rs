use crate::analysis_problem::{DiagnosticMessage, FullName};

/// A PostgreSQL DROP TYPE or DROP DOMAIN validation failure.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropTypeProblem {
    /// The target does not exist.
    Missing(FullName),
    /// The target is ineligible for the written statement.
    WrongKind(FullName),
    /// The target qualifies another database.
    CrossDatabase(FullName),
    /// A registered dependent blocks restrictive removal.
    Dependency(FullName),
    /// Analysis cannot apply a required cascading removal.
    UnsupportedCascade(FullName),
}

impl DropTypeProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::Missing(_) => "drop_type_missing",
            Self::WrongKind(_) => "drop_type_wrong_kind",
            Self::CrossDatabase(_) => "drop_type_cross_database",
            Self::Dependency(_) => "drop_type_dependency",
            Self::UnsupportedCascade(_) => "drop_type_unsupported_cascade",
        }
    }
}

impl DiagnosticMessage for DropTypeProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::Missing(name) => format!("type {name} does not exist"),
            Self::WrongKind(name) => format!("type {name} cannot be dropped by this statement"),
            Self::CrossDatabase(name) => format!("cross-database type reference {name}"),
            Self::Dependency(name) => format!("{name} depends on the type"),
            Self::UnsupportedCascade(name) => {
                format!("cascading removal of {name} is not supported")
            }
        }
    }
}
