//! PostgreSQL text search parser declaration analysis and application.

use crate::{
    AstAndContextPair, StringSpan,
    ast::{
        Literal, Name, ObjectKind,
        text_search_declaration::{
            TextSearchDeclaration as Syntax, TextSearchOption, TextSearchOptionValue,
        },
    },
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, OwnershipIdentity, SemAst, TypeReference,
        search_path::{DatabaseNameError, postgres_creation_schema, postgres_local_name},
    },
};

/// Catalog identity and resolved routines for a PostgreSQL text search parser.
#[derive(Clone, Debug)]
pub struct TextSearchParserDefinition {
    name: FullName,
    start: OwnershipIdentity,
    gettoken: OwnershipIdentity,
    end: OwnershipIdentity,
    lextypes: OwnershipIdentity,
    headline: Option<OwnershipIdentity>,
}

impl TextSearchParserDefinition {
    /// Qualified parser name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Exact callback identities, in declaration-role order.
    pub fn callbacks(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        [&self.start, &self.gettoken, &self.end, &self.lextypes]
            .into_iter()
            .chain(self.headline.iter())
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
    /// No routine matched the required input signature.
    MissingCallback,
    /// The resolved routine has the wrong result type.
    WrongReturnType,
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
    resolved: Option<OwnershipIdentity>,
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

    /// Exact routine identity, including when its return type is invalid.
    pub const fn resolved(&self) -> Option<&OwnershipIdentity> {
        self.resolved.as_ref()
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
        let mut first_error = None;
        let options = syntax
            .options()
            .iter()
            .map(|option| {
                let (outcome, error) = analyze_option(option, context);
                first_error = first_error.take().or(error);
                outcome
            })
            .collect::<Vec<_>>();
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
            options,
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

use TextSearchParserFailure as Failure;

struct ValidationError {
    failure: Failure,
    message: String,
    location: Option<StringSpan>,
}

fn finish_definition(
    name: FullName,
    options: &[TextSearchParserOption],
    context: &impl ParseContext,
) -> Result<TextSearchParserDefinition, ValidationError> {
    let callback = |key| {
        options
            .iter()
            .rev()
            .filter(|option| option.key() == key)
            .find_map(TextSearchParserOption::resolved)
            .cloned()
    };
    let required = |key| {
        callback(key).ok_or_else(|| ValidationError {
            failure: Failure::MissingCallbackOption,
            message: format!("text search parser requires {key}"),
            location: None,
        })
    };
    let definition = TextSearchParserDefinition {
        name: name.clone(),
        start: required("start")?,
        gettoken: required("gettoken")?,
        end: required("end")?,
        lextypes: required("lextypes")?,
        headline: callback("headline"),
    };
    if context.text_search_parser(&name).is_some() {
        return Err(ValidationError {
            failure: Failure::DuplicateParser,
            message: format!("text search parser {name} already exists"),
            location: None,
        });
    }
    Ok(definition)
}

fn analyze_option(
    option: &TextSearchOption,
    context: &impl ParseContext,
) -> (TextSearchParserOption, Option<ValidationError>) {
    let (requested, callback) = match option.value() {
        Some(TextSearchOptionValue::Name(name)) => (
            Some(name.parts().to_vec()),
            postgres_local_name(name.parts(), context).map(Some),
        ),
        Some(TextSearchOptionValue::Literal(Literal::String(name))) => (
            Some(vec![name.clone()]),
            Ok(Some(FullName::from_local_name(name))),
        ),
        _ => (None, Ok(None)),
    };
    let mut option_outcome = TextSearchParserOption {
        key: option.key().to_owned(),
        requested,
        resolved: None,
        failure: None,
    };
    let error = bind_callback(&mut option_outcome, callback, context)
        .err()
        .map(|(failure, message)| ValidationError {
            failure,
            message,
            location: option.location(),
        });
    option_outcome.failure = error.as_ref().map(|error| error.failure);
    (option_outcome, error)
}

fn bind_callback(
    option: &mut TextSearchParserOption,
    callback: Result<Option<FullName>, DatabaseNameError<'_>>,
    context: &impl ParseContext,
) -> Result<(), (Failure, String)> {
    let key = option.key();
    let (arguments, result): (&[&str], _) = match key {
        "start" => (&["internal", "int4"], "internal"),
        "gettoken" => (&["internal", "internal", "internal"], "internal"),
        "end" => (&["internal"], "void"),
        "lextypes" => (&["internal"], "internal"),
        "headline" => (&["internal", "internal", "tsquery"], "internal"),
        _ => {
            return Err((
                Failure::UnknownOption,
                format!("unrecognized text search parser option {key:?}"),
            ));
        }
    };
    let callback = callback.map_err(|error| {
        (
            Failure::from_name_error(&error, Failure::InvalidCallbackName),
            error.to_string(),
        )
    })?;
    let callback = callback.ok_or_else(|| {
        (
            Failure::InvalidCallbackName,
            format!("{key} requires a function name"),
        )
    })?;
    let builtin =
        |name| TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", name), false);
    let signature = arguments
        .iter()
        .map(|name| Some(builtin(name)))
        .collect::<Vec<_>>();
    let function = context
        .find_exact_function(&callback, &signature)
        .ok_or_else(|| {
            (
                Failure::MissingCallback,
                format!(
                    "{key} function {callback}({}) does not exist",
                    arguments.join(", ")
                ),
            )
        })?;
    let failure = if function
        .overload()
        .ret_type()
        .as_ref()
        .is_some_and(|ty| ty.same_catalog_type(&builtin(result), context))
    {
        Ok(())
    } else {
        Err((
            Failure::WrongReturnType,
            format!("{key} function {callback} must return {result}"),
        ))
    };
    option.resolved = Some(OwnershipIdentity::with_arguments(
        ObjectKind::FUNCTION,
        function.name(),
        &function.overload().identity_arguments(),
    ));
    failure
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
