//! Unresolved PostgreSQL CREATE SERVER syntax.

use ::sql_fun_core::IVec;

use crate::{
    ast::{
        FdwOption, TryFromWithTokens,
        deparse::{DeparseError, SqlEmit, SqlWriter},
    },
    error::AnalysisError,
    syn::{CreateForeignServerStmt, Opt, ScanToken, Token},
};

/// A PostgreSQL foreign-server declaration before semantic analysis.
#[derive(Clone, Debug)]
pub struct ForeignServer {
    name: String,
    wrapper: String,
    if_not_exists: bool,
    server_type: Option<String>,
    version: Option<String>,
    options: Vec<FdwOption>,
}

impl ForeignServer {
    /// Logical server identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Referenced wrapper identifier.
    pub fn wrapper(&self) -> &str {
        &self.wrapper
    }

    /// Whether creation is guarded by IF NOT EXISTS.
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }

    /// Written TYPE clause value.
    pub fn server_type(&self) -> Option<&str> {
        self.server_type.as_deref()
    }

    /// Written VERSION clause value.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Written options in source order.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
}

impl TryFromWithTokens<&CreateForeignServerStmt> for ForeignServer {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &CreateForeignServerStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let if_not_exists = value.get_if_not_exists();
        // The protobuf strings conflate an omitted clause and an explicit empty string.
        let mut has_type = false;
        let mut has_version = false;
        for token in tokens
            .iter()
            .filter(|token| {
                !matches!(
                    token.get_token().as_inner(),
                    Some(Token::SqlComment | Token::CComment)
                )
            })
            .skip(if if_not_exists { 6 } else { 3 })
        {
            match token.get_token().as_inner() {
                Some(Token::Foreign) => break,
                Some(Token::TypeP) => has_type = true,
                Some(Token::VersionP) => has_version = true,
                _ => {}
            }
        }
        Ok(Self {
            name: value.get_servername(),
            wrapper: value.get_fdwname(),
            if_not_exists,
            server_type: if has_type {
                Some(value.get_servertype())
            } else {
                None
            },
            version: if has_version {
                Some(value.get_version())
            } else {
                None
            },
            options: FdwOption::collect(value.get_options())?,
        })
    }
}

impl SqlEmit for ForeignServer {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE SERVER")?;
        writer.sql("CREATE SERVER ");
        if self.if_not_exists() {
            writer.sql("IF NOT EXISTS ");
        }
        writer.ident(self.name())?;
        if let Some(value) = self.server_type() {
            writer.sql(" TYPE ");
            writer.string(value)?;
        }
        if let Some(value) = self.version() {
            writer.sql(" VERSION ");
            writer.string(value)?;
        }
        writer.sql(" FOREIGN DATA WRAPPER ");
        writer.ident(self.wrapper())?;
        FdwOption::emit_options(self.options(), writer)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementKind},
        parse_statements::parse_statements,
    };

    #[test]
    fn preserves_empty_clauses_and_quoted_names_through_rendering() -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = r#"CREATE SERVER IF NOT EXISTS /* comment */ "My.Server"
            TYPE '' VERSION '' FOREIGN DATA WRAPPER "My Wrapper"
            OPTIONS ("Mode" 'a''b')"#;
        let statement = parse_statements(sql, dialect).next().unwrap()?;
        let rendered = statement.deparse_sql(dialect)?;
        for statement in [
            statement,
            parse_statements(&rendered, dialect).next().unwrap()?,
        ] {
            assert_eq!(statement.kind(), StatementKind::ForeignServer);
            let server = statement.foreign_server().unwrap();
            assert_eq!(server.name(), "My.Server");
            assert_eq!(server.wrapper(), "My Wrapper");
            assert!(server.if_not_exists());
            assert_eq!(server.server_type(), Some(""));
            assert_eq!(server.version(), Some(""));
            assert_eq!(server.options()[0].name(), "Mode");
            assert_eq!(server.options()[0].value(), "a'b");
        }
        Ok(())
    }
}
