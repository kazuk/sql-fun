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

/// A mapping declaration or removal, before role and server lookup.
#[derive(Debug, Clone)]
pub struct UserMapping {
    principal: PrivilegeGrantee,
    server: String,
    conditional: bool,
    create_options: Option<Vec<FdwOption>>,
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
    /// Options in source order for CREATE, or None for DROP.
    pub fn create_options(&self) -> Option<&[FdwOption]> {
        self.create_options.as_deref()
    }
    pub(super) const fn kind(&self) -> StatementKind {
        if self.create_options.is_some() {
            StatementKind::CreateUserMapping
        } else {
            StatementKind::DropUserMapping
        }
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
            create_options: Some(FdwOption::collect(stmt.get_options())?),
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
            create_options: None,
        })
    }
}
impl SqlEmit for UserMapping {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.postgres_only("USER MAPPING")?;
        if self.create_options.is_some() {
            w.sql("CREATE USER MAPPING ");
            if self.conditional {
                w.sql("IF NOT EXISTS ");
            }
        } else {
            w.sql("DROP USER MAPPING ");
            if self.conditional {
                w.sql("IF EXISTS ");
            }
        }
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
