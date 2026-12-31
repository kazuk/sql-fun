//! PostgreSQL text search parser declaration analysis and application.

use std::collections::BTreeMap;

use crate::{
    AstAndContextPair, StringSpan,
    ast::{DeclarationOption, DeclarationOptionValue, Literal, Name, OptionDeclaration as Syntax},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, SemAst,
        search_path::{DatabaseNameError, postgres_creation_schema, postgres_local_name},
    },
};

/// Stable identity of a single text search parser creation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextSearchParserId(u64);

impl TextSearchParserId {
    pub(crate) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("parser identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Catalog name and opaque callbacks for a PostgreSQL text search parser.
#[derive(Clone, Debug)]
pub struct TextSearchParserDefinition {
    name: FullName,
    callbacks: BTreeMap<TextSearchParserCallbackKind, Vec<String>>,
}

impl TextSearchParserDefinition {
    /// Qualified parser name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    pub(crate) const fn callback_bindings(
        &self,
    ) -> &BTreeMap<TextSearchParserCallbackKind, Vec<String>> {
        &self.callbacks
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum TextSearchParserCallbackKind {
    Start,
    GetToken,
    End,
    LexTypes,
    Headline,
}

impl TextSearchParserCallbackKind {
    const ALL: [Self; 5] = [
        Self::Start,
        Self::GetToken,
        Self::End,
        Self::LexTypes,
        Self::Headline,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::GetToken => "gettoken",
            Self::End => "end",
            Self::LexTypes => "lextypes",
            Self::Headline => "headline",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

#[derive(Clone, Debug, Default)]
struct AnalyzedParserOptions {
    outcomes: Vec<TextSearchParserOption>,
    bindings: BTreeMap<TextSearchParserCallbackKind, Vec<String>>,
}

impl AnalyzedParserOptions {
    fn analyze(syntax: &Syntax, context: &impl ParseContext) -> (Self, Option<ValidationError>) {
        let mut options = Self::default();
        let mut first_error = None;
        for option in syntax.options() {
            let kind = TextSearchParserCallbackKind::from_key(option.key());
            let (outcome, error) = analyze_option(option, kind, context);
            if error.is_none()
                && let (Some(kind), Some(identifier)) = (kind, outcome.requested())
            {
                options.bindings.insert(kind, identifier.to_vec());
            }
            first_error = first_error.or(error);
            options.outcomes.push(outcome);
        }
        (options, first_error)
    }

    fn validate_required(&self) -> Result<(), ValidationError> {
        for kind in TextSearchParserCallbackKind::ALL {
            let key = kind.key();
            if kind != TextSearchParserCallbackKind::Headline && !self.bindings.contains_key(&kind)
            {
                return Err(ValidationError {
                    failure: Failure::MissingCallbackOption,
                    message: format!("text search parser requires {key}"),
                    location: None,
                });
            }
        }
        Ok(())
    }
}

/// Reason a text search parser declaration cannot be applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextSearchParserFailure {
    /// The requested database name is unknown.
    UnknownDatabase,
    /// The requested related database has no available schema.
    RelatedDatabase,
    /// The written target cannot be used in this database.
    InvalidTarget,
    /// The requested schema does not exist or the search path has no creation schema.
    MissingSchema,
    /// The option key is unsupported.
    UnknownOption,
    /// The callback value is not a usable routine name.
    InvalidCallbackName,
    /// A required callback option was omitted.
    MissingCallbackOption,
    /// The target already names a registered parser.
    DuplicateParser,
}

/// Completed analysis of one written parser option.
#[derive(Clone, Debug)]
pub struct TextSearchParserOption {
    key: String,
    requested: Option<Vec<String>>,
    failure: Option<TextSearchParserFailure>,
}

impl TextSearchParserOption {
    /// Written option key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Written routine name components, when the value names a routine.
    pub fn requested(&self) -> Option<&[String]> {
        self.requested.as_deref()
    }

    /// Validation outcome for this option.
    pub const fn failure(&self) -> Option<TextSearchParserFailure> {
        self.failure
    }
}

/// Analyzed PostgreSQL text search parser declaration.
#[derive(Clone, Debug)]
pub struct CreateTextSearchParser {
    requested: Vec<String>,
    name: Option<FullName>,
    options: Vec<TextSearchParserOption>,
    applicability: Result<TextSearchParserDefinition, TextSearchParserFailure>,
}

impl CreateTextSearchParser {
    /// Written parser name components.
    pub fn requested(&self) -> &[String] {
        &self.requested
    }

    /// Qualified target when namespace resolution succeeded.
    pub const fn name(&self) -> Option<&FullName> {
        self.name.as_ref()
    }

    /// Completed option outcomes in source order.
    pub fn options(&self) -> &[TextSearchParserOption] {
        &self.options
    }

    /// Catalog applicability or the first failure in PostgreSQL validation order.
    pub const fn applicability(
        &self,
    ) -> &Result<TextSearchParserDefinition, TextSearchParserFailure> {
        &self.applicability
    }

    /// The definition if the declaration is applicable.
    pub const fn definition(&self) -> Option<&TextSearchParserDefinition> {
        match &self.applicability {
            Ok(definition) => Some(definition),
            Err(_) => None,
        }
    }

    pub(crate) fn analyze(
        syntax: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let target = creation_name(syntax.name(), context);
        let (options, first_error) = AnalyzedParserOptions::analyze(syntax, context);
        let name = target.as_ref().ok().cloned();
        let applicability = target.and_then(|name| match first_error {
            Some(error) => Err(error),
            None => finish_definition(name, &options, context),
        });
        let applicability = match applicability {
            Ok(definition) => Ok(definition),
            Err(error) => {
                context.report_analysis_problem(AnalysisProblem::InvalidTextSearchParser(
                    error.message,
                    error.location.as_ref().map(Into::into),
                ))?;
                Err(error.failure)
            }
        };
        Ok(Self {
            requested: syntax.name().parts().to_vec(),
            name,
            options: options.outcomes,
            applicability,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let Some(definition) = statement.definition() {
            context = context.register_text_search_parser(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateTextSearchParser(Box::new(statement)),
            context,
        ))
    }
}

use self::TextSearchParserFailure as Failure;

struct ValidationError {
    failure: Failure,
    message: String,
    location: Option<StringSpan>,
}

fn finish_definition(
    name: FullName,
    options: &AnalyzedParserOptions,
    context: &impl ParseContext,
) -> Result<TextSearchParserDefinition, ValidationError> {
    options.validate_required()?;
    if context.text_search_parser(&name).is_some() {
        return Err(ValidationError {
            failure: Failure::DuplicateParser,
            message: format!("text search parser {name} already exists"),
            location: None,
        });
    }
    Ok(TextSearchParserDefinition {
        name,
        callbacks: options.bindings.clone(),
    })
}

fn analyze_option(
    option: &DeclarationOption,
    kind: Option<TextSearchParserCallbackKind>,
    _context: &impl ParseContext,
) -> (TextSearchParserOption, Option<ValidationError>) {
    let requested = match option.value() {
        Some(DeclarationOptionValue::Name(name)) => Some(name.parts().to_vec()),
        Some(DeclarationOptionValue::Literal(Literal::String(name))) => Some(vec![name.clone()]),
        _ => None,
    };
    let error = match kind {
        None => Some((
            Failure::UnknownOption,
            format!("unrecognized text search parser option {:?}", option.key()),
        )),
        Some(kind) if option.is_array() || requested.is_none() => Some((
            Failure::InvalidCallbackName,
            format!("{} requires a function name", kind.key()),
        )),
        Some(_) => None,
    };
    let outcome = TextSearchParserOption {
        key: option.key().to_owned(),
        requested,
        failure: error.as_ref().map(|(failure, _)| *failure),
    };
    let error = error.map(|(failure, message)| ValidationError {
        failure,
        message,
        location: option.location(),
    });
    (outcome, error)
}

fn creation_name(written: &Name, context: &impl ParseContext) -> Result<FullName, ValidationError> {
    let name = postgres_local_name(written.parts(), context).map_err(|error| ValidationError {
        failure: Failure::from_name_error(&error, Failure::InvalidTarget),
        message: error.to_string(),
        location: None,
    })?;
    if let Some(schema) = postgres_creation_schema(context, name.schema()) {
        return Ok(name.replace_schema(&schema));
    }
    Err(ValidationError {
        failure: Failure::MissingSchema,
        message: name.schema().map_or_else(
            || "no schema selected for text search parser creation".to_owned(),
            |schema| format!("schema {schema} does not exist"),
        ),
        location: None,
    })
}

impl TextSearchParserFailure {
    const fn from_name_error(error: &DatabaseNameError<'_>, invalid: Self) -> Self {
        match error {
            DatabaseNameError::InvalidName => invalid,
            DatabaseNameError::Unknown(_) => Self::UnknownDatabase,
            DatabaseNameError::Related(_) => Self::RelatedDatabase,
        }
    }
}
