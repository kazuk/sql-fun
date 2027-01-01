use crate::analysis_problem::{AnalysisProblem, DiagnosticMessage};

/// A diagnostic emitted while planning PostgreSQL foreign-data wrapper removal.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropForeignDataWrapperProblem {
    /// A registered dependency blocks DROP FOREIGN DATA WRAPPER.
    Dependency(String),
    /// A registered object in the DROP FOREIGN DATA WRAPPER plan cannot be removed.
    UnsupportedRemoval(String),
}

impl DropForeignDataWrapperProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::Dependency(_) => "drop_foreign_data_wrapper_dependency",
            Self::UnsupportedRemoval(_) => "drop_foreign_data_wrapper_unsupported_removal",
        }
    }
}

impl DiagnosticMessage for DropForeignDataWrapperProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::Dependency(name) => {
                format!("cannot drop foreign-data wrapper because {name} depends on it")
            }
            Self::UnsupportedRemoval(name) => {
                format!(
                    "DROP FOREIGN DATA WRAPPER requires removing {name}, which cannot be removed"
                )
            }
        }
    }
}

impl AnalysisProblem {
    /// Report a dependency that blocks DROP FOREIGN DATA WRAPPER.
    #[must_use]
    pub const fn drop_foreign_data_wrapper_dependency(name: String) -> Self {
        Self::DropForeignDataWrapper(DropForeignDataWrapperProblem::Dependency(name))
    }

    /// Report a required removal that DROP FOREIGN DATA WRAPPER cannot apply.
    #[must_use]
    pub const fn drop_foreign_data_wrapper_unsupported_removal(name: String) -> Self {
        Self::DropForeignDataWrapper(DropForeignDataWrapperProblem::UnsupportedRemoval(name))
    }
}
