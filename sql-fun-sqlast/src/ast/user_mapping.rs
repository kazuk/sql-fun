//! PostgreSQL user mapping syntax.
use crate::{
    ast::{
        FdwOption, PrivilegeGrantee, StatementKind,
        deparse::{DeparseError, SqlEmit, SqlWriter},
        postgres::required,
    },
    error::AnalysisError,
    syn::{CreateUserMappingStmt, DropUserMappingStmt, Opt},
};

/// The mapping operation and its operation-specific syntax.
#[derive(Debug, Clone)]
pub enum UserMappingOperation {
    /// CREATE with options in source order.
    Create(Vec<FdwOption>),
    /// DROP has no option list.
    Drop,
}

impl UserMappingOperation {
    fn create(stmt: &CreateUserMappingStmt) -> Result<Self, AnalysisError> {
        Ok(Self::Create(FdwOption::collect(stmt.get_options())?))
    }

    const fn drop_mapping() -> Self {
        Self::Drop
    }

    const fn kind(&self) -> StatementKind {
        match self {
            Self::Create(_) => StatementKind::CreateUserMapping,
            Self::Drop => StatementKind::DropUserMapping,
        }
    }

    fn emit_prefix(&self, w: &mut SqlWriter, conditional: bool) {
        let (command, guard) = match self {
            Self::Create(_) => ("CREATE USER MAPPING ", "IF NOT EXISTS "),
            Self::Drop => ("DROP USER MAPPING ", "IF EXISTS "),
        };
        w.sql(command);
        if conditional {
            w.sql(guard);
        }
    }
}

/// A mapping declaration or removal, before role and server lookup.
#[derive(Debug, Clone)]
pub struct UserMapping {
    principal: PrivilegeGrantee,
    server: String,
    conditional: bool,
    operation: UserMappingOperation,
}

impl UserMapping {
    /// Local role specification.
    pub const fn principal(&self) -> &PrivilegeGrantee {
        &self.principal
    }
    /// Logical server name.
    pub fn server(&self) -> &str {
        &self.server
    }
    /// Whether IF EXISTS or IF NOT EXISTS was specified.
    pub const fn conditional(&self) -> bool {
        self.conditional
    }
    /// Operation specified by the statement.
    pub const fn operation(&self) -> &UserMappingOperation {
        &self.operation
    }

    /// Options in source order for CREATE, or None for DROP.
    pub fn create_options(&self) -> Option<&[FdwOption]> {
        match self.operation() {
            UserMappingOperation::Create(options) => Some(options),
            UserMappingOperation::Drop => None,
        }
    }
    pub(super) const fn kind(&self) -> StatementKind {
        self.operation.kind()
    }
}

impl TryFrom<&CreateUserMappingStmt> for UserMapping {
    type Error = AnalysisError;
    fn try_from(stmt: &CreateUserMappingStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            principal: PrivilegeGrantee::try_from(&required(
                stmt.get_user().as_inner(),
                "mapping principal",
            )?)?,
            server: stmt.get_servername(),
            conditional: stmt.get_if_not_exists(),
            operation: UserMappingOperation::create(stmt)?,
        })
    }
}
impl TryFrom<&DropUserMappingStmt> for UserMapping {
    type Error = AnalysisError;
    fn try_from(stmt: &DropUserMappingStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            principal: PrivilegeGrantee::try_from(&required(
                stmt.get_user().as_inner(),
                "mapping principal",
            )?)?,
            server: stmt.get_servername(),
            conditional: stmt.get_missing_ok(),
            operation: UserMappingOperation::drop_mapping(),
        })
    }
}
impl SqlEmit for UserMapping {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.postgres_only("USER MAPPING")?;
        self.operation.emit_prefix(w, self.conditional);
        w.sql("FOR ");
        self.principal.emit(w)?;
        w.sql(" SERVER ");
        w.ident(&self.server)?;
        if let Some(options) = self.create_options() {
            FdwOption::emit_options(options, w)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementKind},
        parse_statements::parse_statements,
    };

    #[test]
    fn user_mapping_round_trip_preserves_principal_and_options() -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = r#"CREATE USER MAPPING IF NOT EXISTS FOR "Local Role" SERVER "My.Server" OPTIONS (user 'remote')"#;
        let statement = parse_statements(sql, dialect).next().unwrap()?;
        let rendered = statement.deparse_sql(dialect)?;
        let parsed = parse_statements(&rendered, dialect).next().unwrap()?;
        assert_eq!(parsed.kind(), StatementKind::CreateUserMapping);
        let mapping = parsed.user_mapping().unwrap();
        assert_eq!(mapping.principal().name(), Some("Local Role"));
        assert_eq!(mapping.server(), "My.Server");
        assert!(mapping.conditional());
        assert_eq!(mapping.create_options().unwrap()[0].value(), "remote");
        Ok(())
    }
}
