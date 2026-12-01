use crate::{ast::client_type::invalid, error::AnalysisError, syn::decode_postgres_identifier};
use ::combine::{Parser, satisfy};

/// Local lexical representation; existing dialect scanners own keyword policy.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TypeToken {
    text: String,
    keyword: bool,
    first_name: bool,
    integer: bool,
}

impl TypeToken {
    pub(super) fn symbol(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            keyword: false,
            first_name: false,
            integer: false,
        }
    }

    pub(super) fn identifier(text: &str) -> Self {
        Self {
            first_name: true,
            ..Self::symbol(text)
        }
    }

    pub(super) fn is_keyword(&self, word: &str) -> bool {
        self.keyword && self.text == word
    }

    pub(super) fn is_symbol(&self, symbol: &str) -> bool {
        !self.first_name && !self.keyword && self.text == symbol
    }

    pub(super) fn name<'a>(first: bool) -> impl Parser<&'a [Self], Output = String> {
        satisfy(move |token: Self| {
            if first {
                token.first_name
            } else {
                token.first_name || token.keyword
            }
        })
        .map(|token: Self| token.text)
    }

    pub(super) fn keyword<'a>(word: &'static str) -> impl Parser<&'a [Self], Output = ()> {
        satisfy(move |token: Self| token.is_keyword(word)).map(|_| ())
    }

    pub(super) fn punctuation<'a>(symbol: &'static str) -> impl Parser<&'a [Self], Output = ()> {
        satisfy(move |token: Self| token.is_symbol(symbol)).map(|_| ())
    }

    pub(super) fn integer<'a>() -> impl Parser<&'a [Self], Output = String> {
        satisfy(|token: Self| token.integer).map(|token: Self| token.text)
    }
}

pub(super) struct TypeTokens(Vec<TypeToken>);

impl TypeTokens {
    pub(super) fn as_slice(&self) -> &[TypeToken] {
        &self.0
    }

    pub(super) fn postgres(input: &str) -> Result<Self, AnalysisError> {
        use ::pg_query::protobuf::{KeywordKind, Token};
        let scanned = ::pg_query::scan(input).map_err(|error| invalid(&error.to_string()))?;
        let mut tokens = Vec::new();
        let mut source = scanned.tokens.iter().peekable();
        while let Some(token) = source.next() {
            let kind = token.token();
            if matches!(kind, Token::SqlComment | Token::CComment) {
                continue;
            }
            let raw = &input[token.start as usize..token.end as usize];
            let result = if matches!(kind, Token::Uident | Token::Ident) {
                TypeToken::identifier(
                    &decode_postgres_identifier(input, token, &mut source)
                        .map_err(|error| invalid(&error))?,
                )
            } else if token.keyword_kind() != KeywordKind::NoKeyword {
                let mut result = TypeToken::identifier(&raw.to_ascii_lowercase());
                result.keyword = true;
                result.first_name = matches!(
                    token.keyword_kind(),
                    KeywordKind::UnreservedKeyword | KeywordKind::TypeFuncNameKeyword
                );
                result
            } else {
                let mut result = TypeToken::symbol(raw);
                result.integer = kind == Token::Iconst;
                result
            };
            tokens.push(result);
        }
        Ok(Self(tokens))
    }

    #[cfg(feature = "sqlite")]
    pub(super) fn sqlite(input: &str) -> Result<Self, AnalysisError> {
        use ::turso_parser::{lexer::Lexer, token::TokenType};
        let mut lexer = Lexer::new(input.as_bytes());
        let mut tokens = Vec::new();
        while let Some(token) = lexer.next() {
            let token = token.map_err(|error| invalid(&error.to_string()))?;
            if token.token_type == TokenType::TK_NONE {
                continue;
            }
            let raw =
                std::str::from_utf8(token.value).map_err(|error| invalid(&error.to_string()))?;
            if token.token_type == TokenType::TK_LBRACKET
                && (tokens.is_empty() || !lexer.remaining().starts_with(b"]"))
            {
                let remaining = std::str::from_utf8(lexer.remaining())
                    .map_err(|error| invalid(&error.to_string()))?;
                let (name, tail) = remaining
                    .split_once(']')
                    .ok_or_else(|| invalid("unterminated bracket-quoted identifier"))?;
                tokens.push(TypeToken::identifier(name));
                lexer = Lexer::new(tail.as_bytes());
            } else if matches!(
                token.token_type.fallback_id_if_ok(),
                TokenType::TK_ID | TokenType::TK_STRING
            ) {
                let name = ::turso_parser::ast::Name::from_string(raw);
                tokens.push(TypeToken::identifier(name.as_str()));
            } else {
                tokens.push(TypeToken::symbol(raw));
            }
        }
        Ok(Self(tokens))
    }

    pub(super) fn interval_modifier(&self) -> bool {
        self.0
            .first()
            .is_some_and(|token| token.is_keyword("interval"))
            && self.0.get(1).is_some_and(|token| {
                ["year", "month", "day", "hour", "minute", "second"]
                    .into_iter()
                    .any(|word| token.is_keyword(word))
            })
    }
}
