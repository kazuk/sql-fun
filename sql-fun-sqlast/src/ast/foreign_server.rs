//! Unresolved PostgreSQL CREATE SERVER syntax.

use ::combine::{Parser, choice, optional, satisfy};
use ::sql_fun_core::IVec;

use crate::{
    ast::{
        FdwOption, TryFromWithTokens,
        deparse::{DeparseError, SqlEmit, SqlWriter},
    },
    error::AnalysisError,
    syn::{CreateForeignServerStmt, KeywordKind, Opt, ScanToken, Token},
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
        let (server_type, version) = server_literal_clauses(tokens)?;
        Ok(Self {
            name: value.get_servername(),
            wrapper: value.get_fdwname(),
            if_not_exists: value.get_if_not_exists(),
            server_type: server_type.map(|()| value.get_servertype()),
            version: version.map(|()| value.get_version()),
            options: FdwOption::collect(value.get_options())?,
        })
    }
}

type Lexeme = (u32, bool);

fn keyword<'a>(expected: Token) -> impl Parser<&'a [Lexeme], Output = ()> {
    satisfy(move |(token, _): Lexeme| token == expected as u32).map(|_| ())
}

fn unicode_escape<'a>() -> impl Parser<&'a [Lexeme], Output = ()> {
    optional((keyword(Token::Uescape), keyword(Token::Sconst))).map(|_| ())
}

fn server_name<'a>() -> impl Parser<&'a [Lexeme], Output = ()> {
    choice((
        (keyword(Token::Uident), unicode_escape()).map(|_| ()),
        satisfy(|(_, is_name): Lexeme| is_name).map(|_| ()),
    ))
}

fn string_literal<'a>() -> impl Parser<&'a [Lexeme], Output = ()> {
    choice((
        keyword(Token::Sconst),
        (keyword(Token::Usconst), unicode_escape()).map(|_| ()),
    ))
}

// The protobuf conflates omitted clauses, explicit empty strings, and VERSION
// NULL. Only recognize the prefix through FOREIGN DATA WRAPPER here.
fn server_literal_clauses(
    tokens: &IVec<ScanToken>,
) -> Result<(Option<()>, Option<()>), AnalysisError> {
    let lexemes: Vec<_> = tokens
        .iter()
        .filter_map(|token| {
            let kind = token.get_token().as_inner()?;
            if matches!(kind, Token::SqlComment | Token::CComment) {
                return None;
            }
            let is_name = matches!(kind, Token::Ident)
                || matches!(
                    token.get_keyword_kind().as_inner(),
                    Some(KeywordKind::UnreservedKeyword | KeywordKind::ColNameKeyword)
                );
            Some((kind as u32, is_name))
        })
        .collect();
    let mut prefix = (
        keyword(Token::Create),
        keyword(Token::Server),
        optional((
            keyword(Token::IfP),
            keyword(Token::Not),
            keyword(Token::Exists),
        )),
        server_name(),
        optional((keyword(Token::TypeP), string_literal()).map(|_| ())),
        optional(
            (
                keyword(Token::VersionP),
                choice((
                    string_literal().map(Some),
                    keyword(Token::NullP).map(|()| None),
                )),
            )
                .map(|(_, value)| value),
        ),
        (
            keyword(Token::Foreign),
            keyword(Token::DataP),
            keyword(Token::Wrapper),
        ),
    );
    match prefix.parse(lexemes.as_slice()) {
        Ok(((_, _, _, _, server_type, version, _), _)) => Ok((server_type, version.flatten())),
        Err(_) => AnalysisError::raise_unexpected_input("CREATE SERVER clause prefix"),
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

    #[rstest::rstest]
    #[case::omitted("", None, None)]
    #[case::type_only("TYPE ''", Some(""), None)]
    #[case::version_only("VERSION ''", None, Some(""))]
    #[case::both_empty("TYPE '' VERSION ''", Some(""), Some(""))]
    #[case::both_nonempty("TYPE 'service' VERSION '2'", Some("service"), Some("2"))]
    #[case::null_version("TYPE '' VERSION NULL", Some(""), None)]
    #[case::unicode(r#"TYPE U&'!0061' UESCAPE '!' VERSION U&''"#, Some("a"), Some(""))]
    fn preserves_optional_clauses_and_quoted_names_through_rendering(
        #[case] clauses: &str,
        #[case] server_type: Option<&str>,
        #[case] version: Option<&str>,
    ) -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = format!(
            r#"CREATE /* comment */ SERVER IF NOT EXISTS U&"My!002eServer"
            UESCAPE '!' {clauses} FOREIGN DATA WRAPPER "My Wrapper"
            OPTIONS ("Mode" 'a''b')"#
        );
        let statement = parse_statements(&sql, dialect).next().unwrap()?;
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
            assert_eq!(server.server_type(), server_type);
            assert_eq!(server.version(), version);
            assert_eq!(server.options()[0].name(), "Mode");
            assert_eq!(server.options()[0].value(), "a'b");
        }
        Ok(())
    }
}
