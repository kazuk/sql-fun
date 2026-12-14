//! Converts PostgreSQL collation and text search declarations before catalog resolution.

use crate::{
    StringSpan,
    ast::{
        Literal, Name, TryFromWithTokens,
        postgres::{anchored_token_span, required},
    },
    error::AnalysisError,
    syn::{self, ListOpt, Opt, ScanToken},
};
use ::sql_fun_core::IVec;

#[derive(Clone, Debug)]
pub(crate) struct OptionDeclaration {
    name: Name,
    options: Vec<DeclarationOption>,
}

#[derive(Clone, Debug)]
pub(crate) struct DeclarationOption {
    key: String,
    is_array: bool,
    value: Option<DeclarationOptionValue>,
    // Relative to the statement being converted.
    location: Option<StringSpan>,
}

#[derive(Clone, Debug)]
pub(crate) enum DeclarationOptionValue {
    Name(Name),
    Literal(Literal),
}

impl OptionDeclaration {
    pub(crate) const fn name(&self) -> &Name {
        &self.name
    }

    pub(crate) fn options(&self) -> &[DeclarationOption] {
        &self.options
    }
}

impl DeclarationOption {
    pub(crate) const fn is_array(&self) -> bool {
        self.is_array
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) const fn value(&self) -> Option<&DeclarationOptionValue> {
        self.value.as_ref()
    }

    pub(crate) const fn location(&self) -> Option<StringSpan> {
        self.location
    }
}

impl TryFromWithTokens<&syn::DefineStmt> for OptionDeclaration {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::DefineStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let name = Name::try_from(value.get_defnames())?;
        let options = value
            .get_definition()
            .as_inner()
            .unwrap_or_default()
            .iter()
            .map(|node| DeclarationOption::try_from_with_tokens(node, tokens))
            .collect::<Result<_, _>>()?;
        Ok(Self { name, options })
    }
}

#[cfg(test)]
mod test_template_conversion {
    use crate::{
        ast::{
            Dialect, Literal, StatementKind, StatementNode,
            option_declaration::DeclarationOptionValue,
        },
        parse_statements,
    };

    #[rstest::rstest]
    // These three declarations are identical across the audited 17.6 and 18.1 bundles.
    #[case(
        "intdict_template (LEXIZE = dintdict_lexize, INIT = dintdict_init)",
        &["intdict_template"],
        &[("LEXIZE", &["dintdict_lexize"][..]), ("INIT", &["dintdict_init"][..])]
    )]
    #[case(
        "xsyn_template (LEXIZE = dxsyn_lexize, INIT = dxsyn_init)",
        &["xsyn_template"],
        &[("LEXIZE", &["dxsyn_lexize"][..]), ("INIT", &["dxsyn_init"][..])]
    )]
    #[case(
        "unaccent (INIT = unaccent_init, LEXIZE = unaccent_lexize)",
        &["unaccent"],
        &[("INIT", &["unaccent_init"][..]), ("LEXIZE", &["unaccent_lexize"][..])]
    )]
    #[case(
        r#""App"."Template" (LEXIZE = "App"."Lexize")"#,
        &["App", "Template"],
        &[("LEXIZE", &["App", "Lexize"][..])]
    )]
    #[case(
        "t (LEXIZE = 'Lexize', INIT = app.init, LEXIZE = app.lexize)",
        &["t"],
        &[("LEXIZE", &["Lexize"][..]), ("INIT", &["app", "init"][..]), ("LEXIZE", &["app", "lexize"][..])]
    )]
    fn retains_written_declaration(
        #[case] declaration: &str,
        #[case] expected_name: &[&str],
        #[case] expected_options: &[(&str, &[&str])],
    ) {
        let sql = format!("SELECT 1; CREATE TEXT SEARCH TEMPLATE {declaration};");
        let statement = parse_statements(&sql, Dialect::postgres())
            .nth(1)
            .unwrap()
            .unwrap();
        assert_eq!(statement.kind(), StatementKind::CreateTextSearchTemplate);
        let StatementNode::CreateTextSearchTemplate(template) = statement.node() else {
            panic!("expected CREATE TEXT SEARCH TEMPLATE");
        };
        let statement_sql = statement.span().get_from(&sql).unwrap();
        assert!(
            statement_sql
                .trim_start()
                .starts_with("CREATE TEXT SEARCH TEMPLATE ")
        );
        assert_eq!(template.name.0, expected_name);
        assert_eq!(template.options.len(), expected_options.len());

        let mut remaining_sql = statement_sql;
        for (option, &(token, expected_value)) in template.options.iter().zip(expected_options) {
            assert_eq!(option.key, token.to_ascii_lowercase());
            let (prefix, suffix) = remaining_sql.split_once(token).unwrap();
            let offset = statement_sql.len() - remaining_sql.len() + prefix.len();
            let location = option.location.as_ref().unwrap();
            assert_eq!(location.get_from(statement_sql), Some(token));
            assert_eq!(location, &crate::StringSpan::new(offset, token.len()));
            remaining_sql = suffix;
            match option.value.as_ref().unwrap() {
                DeclarationOptionValue::Name(name) => assert_eq!(name.0, expected_value),
                DeclarationOptionValue::Literal(Literal::String(name)) => {
                    assert_eq!([name.as_str()], expected_value);
                }
                value => panic!("unexpected template option value: {value:?}"),
            }
        }
    }
}

impl TryFromWithTokens<&syn::Node> for DeclarationOption {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        node: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let option = required(node.as_def_elem().as_inner(), "declaration option")?;
        let mut is_array = false;
        let value = option
            .get_arg()
            .as_inner()
            .map(|node| {
                if let Some(typ) = node.as_type_name().as_inner() {
                    is_array = typ
                        .get_array_bounds()
                        .as_inner()
                        .is_some_and(|bounds| !bounds.is_empty());
                    Name::try_from(typ.get_names()).map(DeclarationOptionValue::Name)
                } else if let Some(list) = node.as_list().as_inner() {
                    Name::try_from(list.get_items()).map(DeclarationOptionValue::Name)
                } else {
                    required(Option::<Literal>::from(&node), "declaration option value")
                        .map(DeclarationOptionValue::Literal)
                }
            })
            .transpose()?;
        Ok(Self {
            key: option.get_defname(),
            is_array,
            value,
            location: anchored_token_span(option.get_location(), tokens),
        })
    }
}

#[cfg(test)]
mod test_dictionary_conversion {
    use crate::{
        ast::{
            Dialect, Literal, StatementKind, StatementNode,
            option_declaration::DeclarationOptionValue,
        },
        parse_statements,
    };

    #[test]
    fn retains_dictionary_option_order_values_and_locations() {
        let sql = r#"CREATE TEXT SEARCH DICTIONARY "Search".demo (RULES = 'unaccent', TEMPLATE = "Search".t, TEMPLATE = 'other')"#;
        let statement = parse_statements(sql, Dialect::postgres())
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(statement.kind(), StatementKind::CreateTextSearchDictionary);
        let StatementNode::CreateTextSearchDictionary(dictionary) = statement.node() else {
            panic!("expected CREATE TEXT SEARCH DICTIONARY");
        };
        assert_eq!(dictionary.name().parts(), &["Search", "demo"]);
        let [rules, qualified, quoted] = dictionary.options() else {
            panic!("expected three options");
        };
        assert_eq!(rules.key(), "rules");
        assert_eq!(qualified.key(), "template");
        assert_eq!(quoted.key(), "template");
        assert!(
            matches!(rules.value(), Some(DeclarationOptionValue::Literal(Literal::String(value))) if value == "unaccent")
        );
        assert!(
            matches!(qualified.value(), Some(DeclarationOptionValue::Name(name)) if name.parts() == ["Search", "t"])
        );
        assert!(
            matches!(quoted.value(), Some(DeclarationOptionValue::Literal(Literal::String(value))) if value == "other")
        );
        assert_eq!(rules.location().unwrap().get_from(sql), Some("RULES"));
        assert!(qualified.location().unwrap().offset() < quoted.location().unwrap().offset());
    }
}
