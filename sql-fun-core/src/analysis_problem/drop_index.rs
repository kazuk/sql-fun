use crate::analysis_problem::{AnalysisProblem, DiagnosticMessage};

/// A diagnostic emitted while planning PostgreSQL index removal.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropIndexProblem {
    /// The qualifier selects a different database.
    CrossDatabase(String),
    /// DROP INDEX CONCURRENTLY does not support the target.
    Concurrent(String),
    /// A constraint owns the target index.
    ConstraintOwned(String),
    /// The visible relation is not an index.
    WrongKind(String),
    /// No visible index matches the target.
    Missing(String),
    /// A registered dependency blocks DROP INDEX.
    Dependency(String),
    /// A registered object in the DROP INDEX plan cannot be removed.
    UnsupportedRemoval(String),
}

impl DropIndexProblem {
    /// Report an index reference to another database.
    #[must_use]
    pub fn cross_database(name: &impl std::fmt::Display) -> Self {
        Self::CrossDatabase(name.to_string())
    }

    /// Describe a restriction on concurrent removal.
    #[must_use]
    pub fn concurrent(restriction: &str) -> Self {
        Self::Concurrent(restriction.to_owned())
    }

    /// Identify an index owned by a constraint.
    #[must_use]
    pub fn constraint_owned(name: &impl std::fmt::Display) -> Self {
        Self::ConstraintOwned(name.to_string())
    }

    /// Identify a visible relation of the wrong kind.
    #[must_use]
    pub fn wrong_kind(name: &impl std::fmt::Display) -> Self {
        Self::WrongKind(name.to_string())
    }

    /// Identify an index that could not be found.
    #[must_use]
    pub fn missing(name: &impl std::fmt::Display) -> Self {
        Self::Missing(name.to_string())
    }

    /// Identify a dependent that blocks removal.
    #[must_use]
    pub const fn dependency(name: String) -> Self {
        Self::Dependency(name)
    }

    /// Identify a required removal that cannot be applied.
    #[must_use]
    pub const fn unsupported_removal(name: String) -> Self {
        Self::UnsupportedRemoval(name)
    }

    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::Missing(_) => "drop_index_missing",
            Self::WrongKind(_) => "drop_index_wrong_kind",
            Self::ConstraintOwned(_) => "drop_index_constraint_owned",
            Self::Concurrent(_) => "drop_index_concurrent",
            Self::CrossDatabase(_) => "drop_index_cross_database",
            Self::Dependency(_) => "drop_index_dependency",
            Self::UnsupportedRemoval(_) => "drop_index_unsupported_removal",
        }
    }
}

impl DiagnosticMessage for DropIndexProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::Missing(name) => format!("index {name} does not exist"),
            Self::WrongKind(name) => format!("{name} is not an index"),
            Self::ConstraintOwned(name) => {
                format!("cannot drop index {name} because a constraint requires it")
            }
            Self::Concurrent(name) => format!("DROP INDEX CONCURRENTLY does not support {name}"),
            Self::CrossDatabase(name) => {
                format!("cross-database reference to {name} is not supported")
            }
            Self::Dependency(name) => format!("cannot drop index because {name} depends on it"),
            Self::UnsupportedRemoval(name) => {
                format!("DROP INDEX requires removing {name}, which cannot be removed")
            }
        }
    }
}

impl AnalysisProblem {
    /// Report a PostgreSQL index removal diagnostic.
    #[must_use]
    pub const fn drop_index(problem: DropIndexProblem) -> Self {
        Self::DropIndex(problem)
    }

    /// Report a dependency that blocks DROP INDEX.
    #[must_use]
    pub const fn drop_index_dependency(name: String) -> Self {
        Self::drop_index(DropIndexProblem::dependency(name))
    }

    /// Report a required removal that DROP INDEX cannot apply.
    #[must_use]
    pub const fn drop_index_unsupported_removal(name: String) -> Self {
        Self::drop_index(DropIndexProblem::unsupported_removal(name))
    }
}
