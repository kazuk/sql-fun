use ::sql_fun_core::{PostgresExtensionsParseError, SqlFunArgsBuilderError, SqlFunArgsError};
use ::sql_fun_server_api::SqlFunServerApiError;
use ::sql_fun_sqlast::{ParseDumpFileError, sem::AnalysisError};

use crate::core_wrapping::InvalidEngneVersion;

/// Server API internal errors
#[derive(thiserror::Error, Debug)]
pub enum SqlFunServerError {
    #[error("missing or unknown selected datasource: {0}")]
    InvalidDatasource(String),
    #[error("invalid engine version {0}")]
    InvalidEngineVersion(InvalidEngneVersion),

    #[error("extensions parse error {0}")]
    ExtensionListParse(PostgresExtensionsParseError),

    #[error("context args can not to build {0}")]
    ArgsBuild(#[from] SqlFunArgsBuilderError),

    #[error("context argument error {0}")]
    InvalidArgument(#[from] SqlFunArgsError),

    #[error("semantic analysis failed {0}")]
    Analysis(#[from] AnalysisError),

    #[error("parse dump file failed {0}")]
    ParseDump(#[from] ParseDumpFileError),
}

impl From<InvalidEngneVersion> for SqlFunServerError {
    fn from(value: InvalidEngneVersion) -> Self {
        Self::InvalidEngineVersion(value)
    }
}

impl From<PostgresExtensionsParseError> for SqlFunServerError {
    fn from(value: PostgresExtensionsParseError) -> Self {
        Self::ExtensionListParse(value)
    }
}

impl SqlFunServerError {
    pub(crate) fn invalid_datasource(datasource: &str) -> Self {
        Self::InvalidDatasource(datasource.to_owned())
    }

    const fn is_unexpected(&self) -> bool {
        matches!(self, Self::Analysis(_) | Self::ArgsBuild(_))
    }

    const fn is_context_initialize(&self) -> bool {
        matches!(
            self,
            Self::InvalidDatasource(_)
                | Self::InvalidArgument(_)
                | Self::InvalidEngineVersion(_)
                | Self::ExtensionListParse(_)
        )
    }
}

impl From<SqlFunServerError> for SqlFunServerApiError {
    fn from(value: SqlFunServerError) -> Self {
        if value.is_unexpected() {
            Self::new_unexpected(&value.to_string())
        } else if value.is_context_initialize() {
            Self::new_schema_context_initialize_failed(value)
        } else {
            #[cfg(test)]
            panic!("unknown error {value} no mapping defined");

            #[cfg(not(test))]
            Self::new_unexpected("unknown error")
        }
    }
}
