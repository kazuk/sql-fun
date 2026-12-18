use crate::analysis_problem::{AnalysisProblem, DiagnosticMessage};

/// A diagnostic emitted while planning PostgreSQL schema removal.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropSchemaProblem {
    /// A required schema was absent.
    Missing(String),
    /// A registered dependency blocks DROP SCHEMA.
    Dependency(String),
    /// A registered object in the DROP SCHEMA plan cannot be removed.
    UnsupportedRemoval(String),
}

impl DropSchemaProblem {
    fn missing(name: &str) -> Self {
        Self::Missing(name.to_owned())
    }

    const fn dependency(name: String) -> Self {
        Self::Dependency(name)
    }

    const fn unsupported_removal(name: String) -> Self {
        Self::UnsupportedRemoval(name)
    }

    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::Missing(_) => "drop_schema_missing",
            Self::Dependency(_) => "drop_schema_dependency",
            Self::UnsupportedRemoval(_) => "drop_schema_unsupported_removal",
        }
    }
}

impl DiagnosticMessage for DropSchemaProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::Missing(name) => format!("schema {name} does not exist"),
            Self::Dependency(name) => {
                format!("cannot drop schema due to dependency involving {name}")
            }
            Self::UnsupportedRemoval(name) => {
                format!("DROP SCHEMA requires removing {name}, which cannot be removed")
            }
        }
    }
}

impl AnalysisProblem {
    /// Report a missing DROP SCHEMA target.
    #[must_use]
    pub fn drop_schema_missing(name: &str) -> Self {
        Self::DropSchema(DropSchemaProblem::missing(name))
    }

    /// Report a dependency that blocks DROP SCHEMA.
    #[must_use]
    pub const fn drop_schema_dependency(name: String) -> Self {
        Self::DropSchema(DropSchemaProblem::dependency(name))
    }

    /// Report a required removal that DROP SCHEMA cannot apply.
    #[must_use]
    pub const fn drop_schema_unsupported_removal(name: String) -> Self {
        Self::DropSchema(DropSchemaProblem::unsupported_removal(name))
    }
}
