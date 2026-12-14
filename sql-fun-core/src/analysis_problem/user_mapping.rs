use crate::analysis_problem::DiagnosticMessage;

/// Failure to resolve or change a PostgreSQL user mapping.
#[derive(Clone, Debug, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum UserMappingProblem {
    /// Unknown named local role.
    MissingRole(String),
    /// Unknown server.
    MissingServer(String),
    /// An option name occurs more than once.
    DuplicateOption(String),
    /// The pair already has a mapping.
    Duplicate(String, String),
    /// The pair has no mapping.
    Missing(String, String),
}
impl UserMappingProblem {
    /// The named role could not be resolved.
    #[must_use]
    pub fn missing_role(name: &str) -> Self {
        Self::MissingRole(name.to_owned())
    }
    /// The referenced server could not be resolved.
    #[must_use]
    pub fn missing_server(name: &str) -> Self {
        Self::MissingServer(name.to_owned())
    }
    /// CREATE repeated an option name.
    #[must_use]
    pub fn duplicate_option(name: &str) -> Self {
        Self::DuplicateOption(name.to_owned())
    }
    /// CREATE found an existing pair.
    #[must_use]
    pub fn duplicate(principal: &str, server: &str) -> Self {
        Self::Duplicate(principal.to_owned(), server.to_owned())
    }
    /// DROP found no mapping for this pair.
    #[must_use]
    pub fn missing(principal: &str, server: &str) -> Self {
        Self::Missing(principal.to_owned(), server.to_owned())
    }
}
impl DiagnosticMessage for UserMappingProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::MissingRole(name) => format!("role {name:?} does not exist"),
            Self::MissingServer(name) => format!("server {name:?} does not exist"),
            Self::DuplicateOption(name) => {
                format!("user mapping option {name:?} provided more than once")
            }
            Self::Duplicate(principal, server) => {
                format!("user mapping for {principal} on server {server:?} already exists")
            }
            Self::Missing(principal, server) => {
                format!("user mapping for {principal} on server {server:?} does not exist")
            }
        }
    }
}
