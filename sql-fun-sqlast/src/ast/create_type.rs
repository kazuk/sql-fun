//! Unresolved PostgreSQL shell and base type declarations and settings changes.

use crate::{
    StringSpan,
    ast::{
        Name, StatementKind, SyntaxOption, TryFromWithTokens,
        postgres::{anchored_token_span, required},
    },
    error::AnalysisError,
    syn::{self, ListOpt, Opt, ScanToken, Token},
};
use ::sql_fun_core::IVec;

#[derive(Clone, Debug)]
pub(crate) struct CreateType {
    name: Name,
    definition: Option<Vec<BaseTypeOption>>,
}

#[derive(Clone, Debug)]
pub(crate) struct BaseTypeOption {
    syntax: SyntaxOption,
    explicit_none: bool,
    // Token span relative to the statement being converted.
    location: Option<StringSpan>,
}

impl BaseTypeOption {
    pub(crate) const fn syntax(&self) -> &SyntaxOption {
        &self.syntax
    }

    pub(crate) const fn explicit_none(&self) -> bool {
        self.explicit_none
    }

    pub(crate) const fn location(&self) -> Option<StringSpan> {
        self.location
    }
}

impl CreateType {
    pub(crate) const fn name(&self) -> &Name {
        &self.name
    }

    pub(crate) fn definition(&self) -> Option<&[BaseTypeOption]> {
        self.definition.as_deref()
    }

    pub(super) const fn kind(&self) -> StatementKind {
        if self.definition.is_some() {
            StatementKind::BaseType
        } else {
            StatementKind::ShellType
        }
    }
}

impl TryFromWithTokens<&syn::Node> for BaseTypeOption {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        node: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let option = required(node.as_def_elem().as_inner(), "base type option")?;
        let syntax = SyntaxOption::try_from_with_tokens(&option, tokens)?;
        // PostgreSQL represents both a bare option and an explicit NONE with no argument.
        let explicit_none =
            syntax.value.is_none() && has_explicit_none(option.get_location(), tokens);
        Ok(Self {
            syntax,
            explicit_none,
            location: anchored_token_span(option.get_location(), tokens),
        })
    }
}

fn has_explicit_none(location: i32, tokens: &IVec<ScanToken>) -> bool {
    if location < 0 {
        return false;
    }
    let mut option_tokens = tokens
        .iter()
        .skip_while(|token| token.get_start() < location)
        .map(|token| token.get_token().as_inner())
        .take_while(|token| !matches!(token, Some(Token::Ascii41 | Token::Ascii44)))
        .filter(|token| !matches!(token, Some(Token::CComment | Token::SqlComment)));
    option_tokens.any(|token| matches!(token, Some(Token::Ascii61)))
        && matches!(option_tokens.next(), Some(Some(Token::None)))
}

impl TryFromWithTokens<&syn::DefineStmt> for CreateType {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::DefineStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let name = Name::try_from(value.get_defnames())?;
        let definition = value
            .get_definition()
            .as_inner()
            .filter(|nodes| !nodes.is_empty())
            .map(|nodes| {
                nodes
                    .iter()
                    .map(|node| BaseTypeOption::try_from_with_tokens(node, tokens))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        Ok(Self { name, definition })
    }
}

#[cfg(test)]
mod test_create_type_conversion {
    use crate::{
        ast::{Dialect, Expr, Literal, StatementKind, StatementNode, SyntaxValue},
        parse_statements,
    };

    #[test]
    fn retains_unresolved_shell_and_base_type_declarations() {
        let sql = r#"CREATE TYPE "App"."Amount";
CREATE TYPE "App"."Amount" (
    INPUT = "App"."Read", OUTPUT = "App"."Write",
    INTERNALLENGTH = VARIABLE, DEFAULT = '0', PASSEDBYVALUE,
    STORAGE = extended, LIKE = pg_catalog.text
);"#;

        let mut statements = parse_statements(sql, Dialect::postgres());
        let shell = statements.next().unwrap().unwrap();
        assert_eq!(shell.kind(), StatementKind::ShellType);
        let StatementNode::CreateType(shell_type) = shell.node() else {
            panic!("expected a shell type");
        };
        assert_eq!(shell_type.name.0, ["App", "Amount"]);
        assert!(shell_type.definition.is_none());

        let base = statements.next().unwrap().unwrap();
        assert_eq!(base.kind(), StatementKind::BaseType);
        let StatementNode::CreateType(base_type) = base.node() else {
            panic!("expected a base type");
        };
        assert_eq!(base_type.name.0, ["App", "Amount"]);
        let options = base_type.definition.as_deref().unwrap();
        assert_eq!(
            options
                .iter()
                .map(|opt| opt.syntax.name.as_str())
                .collect::<Vec<_>>(),
            [
                "input",
                "output",
                "internallength",
                "default",
                "passedbyvalue",
                "storage",
                "like"
            ]
        );
        let Some(SyntaxValue::Type(input)) = &options[0].syntax.value else {
            panic!("expected a qualified input function name");
        };
        assert_eq!(input.name.0, ["App", "Read"]);
        assert!(options[2].syntax.value.is_some());
        assert!(matches!(
            &options[3].syntax.value,
            Some(SyntaxValue::Expression(Expr::Literal(Literal::String(value)))) if value == "0"
        ));
        assert!(options[4].syntax.value.is_none());

        assert!(matches!(
            &options[5].syntax.value,
            Some(SyntaxValue::Type(storage)) if storage.name.0 == ["extended"]
        ));
        assert!(matches!(
            &options[6].syntax.value,
            Some(SyntaxValue::Type(source)) if source.name.0 == ["pg_catalog", "text"]
        ));

        let statement_sql = base.span().get_from(sql).unwrap();
        assert_eq!(
            options[4]
                .location
                .as_ref()
                .unwrap()
                .get_from(statement_sql),
            Some("PASSEDBYVALUE")
        );
        assert!(statements.next().is_none());
    }
}

/// Placement relative to an existing enum label.
#[derive(Clone, Debug)]
pub enum EnumPosition {
    /// Insert immediately before this label.
    Before(String),
    /// Insert immediately after this label.
    After(String),
}

/// The requested enum label operation.
#[derive(Clone, Debug)]
pub enum EnumChange {
    /// Add an enum label.
    Add(EnumValueAddition),
    /// Replace an existing label in place.
    Rename(EnumValueRename),
}

/// The inputs to an enum ADD VALUE operation.
#[derive(Clone, Debug)]
pub struct EnumValueAddition {
    label: String,
    position: Option<EnumPosition>,
    if_not_exists: bool,
}

impl EnumValueAddition {
    /// The label to add.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The explicitly supplied position, if any.
    pub const fn position(&self) -> Option<&EnumPosition> {
        self.position.as_ref()
    }

    /// Whether an existing label should be ignored.
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }

    fn from_postgres(statement: &syn::AlterEnumStmt, tokens: &[Token]) -> Self {
        let position = tokens
            .iter()
            .skip_while(|kind| !matches!(kind, Token::Sconst | Token::Usconst))
            .find_map(|kind| match kind {
                Token::Before => Some(EnumPosition::Before(statement.get_new_val_neighbor())),
                Token::After => Some(EnumPosition::After(statement.get_new_val_neighbor())),
                _ => None,
            });
        Self {
            label: statement.get_new_val(),
            position,
            if_not_exists: statement.get_skip_if_new_val_exists(),
        }
    }
}

/// The inputs to an enum RENAME VALUE operation.
#[derive(Clone, Debug)]
pub struct EnumValueRename {
    old: String,
    new: String,
}

impl EnumValueRename {
    /// The existing label.
    pub fn old(&self) -> &str {
        &self.old
    }

    /// The replacement label.
    pub fn new_label(&self) -> &str {
        &self.new
    }

    fn from_postgres(statement: &syn::AlterEnumStmt) -> Self {
        Self {
            old: statement.get_old_val(),
            new: statement.get_new_val(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AlterEnum {
    name: Name,
    change: EnumChange,
}

impl AlterEnum {
    pub(crate) const fn name(&self) -> &Name {
        &self.name
    }

    pub(crate) const fn change(&self) -> &EnumChange {
        &self.change
    }
}

impl TryFromWithTokens<&syn::AlterEnumStmt> for AlterEnum {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        statement: &syn::AlterEnumStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let name = Name::try_from(statement.get_type_name())?;
        // PostgreSQL's string fields cannot distinguish empty labels from absent fields.
        let kinds: Vec<_> = tokens
            .iter()
            .filter_map(|token| token.get_token().as_inner())
            .filter(|token| !matches!(token, Token::CComment | Token::SqlComment))
            .collect();
        let action = kinds.windows(2).find_map(|pair| match pair {
            [action @ (Token::AddP | Token::Rename), Token::ValueP] => Some(action),
            _ => None,
        });
        let change = match action {
            Some(Token::Rename) => EnumChange::Rename(EnumValueRename::from_postgres(statement)),
            Some(Token::AddP) => {
                EnumChange::Add(EnumValueAddition::from_postgres(statement, &kinds))
            }
            _ => return AnalysisError::raise_unexpected_input("enum label alteration"),
        };
        Ok(Self { name, change })
    }
}

#[cfg(test)]
mod test_enum_alter_conversion {
    use crate::{ast::Dialect, parse_statements};

    #[rstest::rstest]
    #[case("ALTER TYPE mood ADD VALUE ''")]
    #[case("ALTER TYPE mood ADD VALUE IF NOT EXISTS 'new' BEFORE ''")]
    #[case("ALTER TYPE mood ADD VALUE 'new' AFTER ''")]
    #[case("ALTER TYPE mood RENAME VALUE '' TO 'new'")]
    #[case("ALTER TYPE mood RENAME VALUE 'old' TO ''")]
    fn round_trips_empty_labels(#[case] sql: &str) -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let statement = parse_statements(sql, dialect).next().expect("statement")?;
        assert_eq!(
            statement.deparse_sql(dialect)?,
            sql.replace("TYPE mood", "TYPE \"mood\"")
        );
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AlterTypeSettings {
    name: Name,
    options: Vec<BaseTypeOption>,
}

impl AlterTypeSettings {
    pub(crate) const fn name(&self) -> &Name {
        &self.name
    }

    pub(crate) fn options(&self) -> &[BaseTypeOption] {
        &self.options
    }
}

impl TryFromWithTokens<&syn::AlterTypeStmt> for AlterTypeSettings {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        statement: &syn::AlterTypeStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let name = Name::try_from(statement.get_type_name())?;
        let options = required(statement.get_options().as_inner(), "base type settings")?
            .iter()
            .map(|node| BaseTypeOption::try_from_with_tokens(node, tokens))
            .collect::<Result<_, _>>()?;
        Ok(Self { name, options })
    }
}

#[cfg(test)]
mod test_alter_type_settings_conversion {
    use crate::{
        ast::{Dialect, StatementKind, StatementNode, SyntaxValue},
        parse_statements,
    };

    #[test]
    fn retains_unresolved_base_type_settings() {
        for (sql, target, receive, send) in [
            (
                "ALTER TYPE ltree SET ( RECEIVE = ltree_recv, SEND = ltree_send );",
                &["ltree"][..],
                &["ltree_recv"][..],
                &["ltree_send"][..],
            ),
            (
                r#"ALTER TYPE "App"."Tree" SET (RECEIVE = "App"."Read", SEND = "App"."Write");"#,
                &["App", "Tree"][..],
                &["App", "Read"][..],
                &["App", "Write"][..],
            ),
        ] {
            let script = format!("SELECT 1;\n{sql}");
            let statement = parse_statements(&script, Dialect::postgres())
                .nth(1)
                .unwrap()
                .unwrap();
            assert_eq!(statement.kind(), StatementKind::AlterTypeSettings);
            let StatementNode::AlterTypeSettings(settings) = statement.node() else {
                panic!("expected base type settings");
            };
            assert_eq!(settings.name.0, target);
            let statement_sql = statement.span().get_from(&script).unwrap();
            assert_eq!(settings.options.len(), 2);
            for (option, (name, function)) in settings
                .options
                .iter()
                .zip([("RECEIVE", receive), ("SEND", send)])
            {
                assert_eq!(option.syntax.name, name.to_ascii_lowercase());
                let Some(SyntaxValue::Type(value)) = &option.syntax.value else {
                    panic!("expected an unresolved function name");
                };
                assert_eq!(value.name.0, function);
                assert_eq!(
                    option.location.as_ref().unwrap().get_from(statement_sql),
                    Some(name)
                );
            }
        }
    }
}
