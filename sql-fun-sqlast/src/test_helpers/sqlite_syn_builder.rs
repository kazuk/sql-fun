#[cfg(feature = "sqlite")]
use crate::SqliteDialect;
use crate::sem::AnalysisError;
#[cfg(feature = "sqlite")]
use crate::syn::sqlite::Expr;
#[cfg(feature = "sqlite")]
use crate::syn::sqlite::Type;

use ::turso_parser::parser::Parser as TursoParser;

#[cfg(feature = "sqlite")]
use crate::syn::sqlite::Cmd;
#[cfg(feature = "sqlite")]
use crate::syn::sqlite::Name;
#[cfg(feature = "sqlite")]
use crate::syn::sqlite::QualifiedName;
#[cfg(feature = "sqlite")]
use crate::syn::sqlite::Stmt;

#[derive(Default)]
pub struct SqliteArrayTypeGate(usize);

impl SqliteArrayTypeGate {
    pub const fn uses(&self) -> usize {
        self.0
    }
}

impl crate::engine_specific::TursoArrayTypeFeature for SqliteArrayTypeGate {
    fn array_type_used(&mut self, _: &Type) -> Result<(), AnalysisError> {
        self.0 += 1;
        Ok(())
    }
}

#[derive(Default)]
pub struct SqliteSynBuilder;

#[rstest::fixture]
pub fn sqlite_syn() -> SqliteSynBuilder {
    SqliteSynBuilder
}

impl SqliteSynBuilder {
    pub fn parse_expression(&self, sql: &str) -> Expr {
        let mut parser = TursoParser::new(sql.as_bytes());
        let Some(Ok(turso_parser::ast::Cmd::Stmt(turso_parser::ast::Stmt::Select(select)))) =
            parser.next()
        else {
            panic!("expected SELECT: {sql}");
        };
        let turso_parser::ast::OneSelect::Select { mut columns, .. } = select.body.select else {
            panic!("expected expression SELECT");
        };
        let turso_parser::ast::ResultColumn::Expr(expr, _) = columns.remove(0) else {
            panic!("expected expression column");
        };
        Expr::from(*expr)
    }

    pub fn parse_command(&self, sql: &str) -> Cmd {
        SqliteDialect::parse(sql)
            .expect("valid SQLite command")
            .expect("command exists")
    }

    pub fn parse_as_stmt(&self, sql: &str) -> Stmt {
        self.parse_command(sql)
            .into_plain_statement()
            .expect("plain statement")
    }

    pub fn name(&self, value: &str) -> Name {
        #[cfg(feature = "sqlite")]
        use crate::syn::sqlite::NameBuilder;
        NameBuilder::default()
            .value(String::from(value))
            .build()
            .unwrap()
    }

    pub fn qualified_name(&self, name: &str) -> QualifiedName {
        #[cfg(feature = "sqlite")]
        use crate::syn::sqlite::QualifiedNameBuilder;

        QualifiedNameBuilder::default()
            .name(self.name(name))
            .build()
            .unwrap()
    }
}
