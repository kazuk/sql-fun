use crate::analysis_problem::DiagnosticMessage;

/// Facts explaining why a foreign server declaration was rejected.
#[derive(Clone, Debug, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum ForeignServerFailure {
    /// The database-wide server name already exists.
    DuplicateServer,
    /// The referenced foreign-data wrapper was absent.
    MissingWrapper(String),
    /// An option name appears more than once.
    DuplicateOption(String),
}

/// Structured validation failure for a named foreign server.
#[derive(Clone, Debug, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct ForeignServerProblem {
    server: String,
    failure: ForeignServerFailure,
}

impl ForeignServerProblem {
    /// Associate the failure with the declaration's logical server name.
    #[must_use]
    pub fn new(server: &str, failure: &ForeignServerFailure) -> Self {
        Self {
            server: server.to_owned(),
            failure: failure.clone(),
        }
    }

    /// Database-wide foreign server name.
    #[must_use]
    pub fn server(&self) -> &str {
        &self.server
    }

    /// Recorded validation failure and its affected identity.
    #[must_use]
    pub const fn failure(&self) -> &ForeignServerFailure {
        &self.failure
    }
}

impl DiagnosticMessage for ForeignServerProblem {
    fn diagnostic_message(&self) -> String {
        match &self.failure {
            ForeignServerFailure::DuplicateServer => {
                format!("foreign server {:?} already exists", self.server)
            }
            ForeignServerFailure::MissingWrapper(wrapper) => {
                format!("foreign-data wrapper {wrapper:?} does not exist")
            }
            ForeignServerFailure::DuplicateOption(option) => {
                format!("foreign server option {option:?} provided more than once")
            }
        }
    }
}
