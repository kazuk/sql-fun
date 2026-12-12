use crate::analysis_problem::{AnalysisProblem, DiagnosticMessage};

/// A diagnostic emitted while planning PostgreSQL extension removal.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropExtensionProblem {
    /// A registered dependency blocks DROP EXTENSION.
    Dependency(String),
    /// A registered object in the DROP EXTENSION plan cannot be removed.
    UnsupportedRemoval(String),
}

impl DropExtensionProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::Dependency(_) => "drop_extension_dependency",
            Self::UnsupportedRemoval(_) => "drop_extension_unsupported_removal",
        }
    }
}

impl DiagnosticMessage for DropExtensionProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::Dependency(name) => format!("cannot drop extension because {name} depends on it"),
            Self::UnsupportedRemoval(name) => {
                format!("DROP EXTENSION requires removing {name}, which cannot be removed")
            }
        }
    }
}

impl AnalysisProblem {
    /// Report a dependency that blocks DROP EXTENSION.
    #[must_use]
    pub const fn drop_extension_dependency(name: String) -> Self {
        Self::DropExtension(DropExtensionProblem::Dependency(name))
    }

    /// Report a required removal that DROP EXTENSION cannot apply.
    #[must_use]
    pub const fn drop_extension_unsupported_removal(name: String) -> Self {
        Self::DropExtension(DropExtensionProblem::UnsupportedRemoval(name))
    }
}
