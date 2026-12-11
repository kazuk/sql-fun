use crate::analysis_problem::{DiagnosticMessage, FullName};

/// A diagnostic emitted while planning PostgreSQL table removal.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropTableProblem {
    /// The visible relation is a different kind.
    WrongKind(FullName),
    /// The target qualifies another database.
    CrossDatabase(FullName),
    /// An extension requires the table.
    ExtensionMember(FullName),
    /// An external dependency blocks restrictive removal.
    Dependency(FullName),
    /// SQL analysis cannot apply a required cascade action.
    UnsupportedCascade(FullName),
}

impl DropTableProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::WrongKind(_) => "drop_table_wrong_kind",
            Self::CrossDatabase(_) => "drop_table_cross_database",
            Self::ExtensionMember(_) => "drop_table_extension_member",
            Self::Dependency(_) => "drop_table_dependency",
            Self::UnsupportedCascade(_) => "drop_table_unsupported_cascade",
        }
    }
}

impl DiagnosticMessage for DropTableProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::WrongKind(name) => format!("{name} is not a table"),
            Self::CrossDatabase(name) => format!("cross-database table reference {name}"),
            Self::ExtensionMember(name) => format!("an extension requires table {name}"),
            Self::Dependency(name) => format!("{name} depends on a table being dropped"),
            Self::UnsupportedCascade(name) => {
                format!("SQL analysis does not support the DROP TABLE CASCADE action for {name}")
            }
        }
    }
}
