//! PostgreSQL text search configuration declaration analysis and application.

use crate::{
    AstAndContextPair, StringSpan,
    ast::Literal,
    ast::option_declaration::{DeclarationOptionValue, OptionDeclaration},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, SemAst,
        problem::CreationProblem,
        search_path::{
            DatabaseNameError, expand_search_path_inst, postgres_creation_schema,
            postgres_local_name,
        },
    },
};
use std::sync::atomic::{AtomicU64, Ordering};

/// Catalog identity of a PostgreSQL text search configuration.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct TextSearchConfigurationDefinition {
    name: FullName,
    serial: u64,
    protected: bool,
}

impl TextSearchConfigurationDefinition {
    pub(crate) fn for_snapshot(&self, builtin: bool) -> Self {
        let mut entry = self.clone();
        entry.protected = builtin && self.name == FullName::with_schema("pg_catalog", "simple");
        entry
    }

    pub(crate) const fn is_protected(&self) -> bool {
        self.protected
    }

    /// Qualified configuration name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
}

/// Reason an analyzed text search configuration cannot be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSearchConfigurationFailure {
    /// The requested database name is unknown.
    UnknownDatabase,
    /// The requested related database has no available schema.
    RelatedDatabase,
    /// The configuration name is outside the current database.
    InvalidName,
    /// The creation schema could not be resolved.
    MissingCreationSchema,
    /// Expected a single PARSER or COPY option.
    InvalidSource,
    /// The COPY source was not found.
    SourceNotFound,
    /// A configuration already exists under the resolved name.
    AlreadyExists,
}

/// Analyzed PostgreSQL text search configuration declaration.
#[derive(Clone, Debug)]
pub struct CreateTextSearchConfiguration {
    name: Option<FullName>,
    source: Option<ConfigurationSource>,
    definition: Result<TextSearchConfigurationDefinition, TextSearchConfigurationFailure>,
}

impl CreateTextSearchConfiguration {
    /// Qualified creation target, when resolved.
    pub const fn name(&self) -> Option<&FullName> {
        self.name.as_ref()
    }

    /// Source selected by this declaration.
    pub const fn source(&self) -> Option<&ConfigurationSource> {
        self.source.as_ref()
    }

    /// The reason the declaration cannot be applied, if rejected.
    pub const fn failure(&self) -> Option<TextSearchConfigurationFailure> {
        match self.definition {
            Ok(_) => None,
            Err(failure) => Some(failure),
        }
    }

    /// The definition if the declaration is applicable.
    pub const fn definition(&self) -> Option<&TextSearchConfigurationDefinition> {
        match &self.definition {
            Ok(definition) => Some(definition),
            Err(_) => None,
        }
    }

    pub(crate) fn analyze(
        syntax: &OptionDeclaration,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut name = None;
        let mut source = None;
        let definition = match resolve_definition(syntax, context, &mut name, &mut source) {
            Ok(definition) => Ok(definition),
            Err((failure, problem)) => {
                context.report_analysis_problem(*problem)?;
                Err(failure)
            }
        };
        Ok(Self {
            name,
            source,
            definition,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &OptionDeclaration,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let Some(definition) = statement.definition() {
            context = context.register_text_search_configuration(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateTextSearchConfiguration(Box::new(statement)),
            context,
        ))
    }
}

type Rejection = (TextSearchConfigurationFailure, Box<AnalysisProblem>);

fn resolve_definition(
    syntax: &OptionDeclaration,
    context: &impl ParseContext,
    resolved_name: &mut Option<FullName>,
    source: &mut Option<ConfigurationSource>,
) -> Result<TextSearchConfigurationDefinition, Rejection> {
    let target = postgres_local_name(syntax.name().parts(), context).map_err(|error| {
        TextSearchConfigurationFailure::from_name_error(
            &error,
            TextSearchConfigurationFailure::InvalidName,
        )
        .problem(error.to_string(), None)
    })?;
    let schema = postgres_creation_schema(context, target.schema()).ok_or_else(|| {
        let message = target.schema().map_or_else(
            || "no schema selected for text search configuration creation".to_owned(),
            |schema| format!("schema {schema} does not exist"),
        );
        TextSearchConfigurationFailure::MissingCreationSchema.problem(message, None)
    })?;
    let name = target.replace_schema(&schema);
    *resolved_name = Some(name.clone());
    *source = Some(select_source(syntax, context)?);
    if context.text_search_configuration(&name).is_some() {
        let span = context.get_span().copied().unwrap_or_default();
        return Err((
            TextSearchConfigurationFailure::AlreadyExists,
            Box::new(AnalysisProblem::creation(CreationProblem::named(
                &name,
                "text search configuration",
                &span,
            ))),
        ));
    }
    Ok(TextSearchConfigurationDefinition {
        name,
        serial: next_serial(),
        protected: false,
    })
}

impl TextSearchConfigurationFailure {
    const fn from_name_error(error: &DatabaseNameError<'_>, invalid: Self) -> Self {
        match error {
            DatabaseNameError::InvalidName => invalid,
            DatabaseNameError::Unknown(_) => Self::UnknownDatabase,
            DatabaseNameError::Related(_) => Self::RelatedDatabase,
        }
    }

    fn problem(self, message: impl Into<String>, location: Option<StringSpan>) -> Rejection {
        (
            self,
            Box::new(AnalysisProblem::InvalidTextSearchConfiguration(
                message.into(),
                location.as_ref().map(Into::into),
            )),
        )
    }
}

fn next_serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut current = NEXT.load(Ordering::Relaxed);
    loop {
        let next = current
            .checked_add(1)
            .expect("configuration identity counter exhausted");
        match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return current,
            Err(observed) => current = observed,
        }
    }
}

/// Declaration-time input, independent of the resulting catalog entry.
#[derive(Clone, Debug)]
pub enum ConfigurationSource {
    /// Unresolved identifier components supplied by PARSER.
    Parser(Vec<String>),
    /// Configuration selected when COPY was analyzed.
    Copy(TextSearchConfigurationDefinition),
}

fn select_source(
    syntax: &OptionDeclaration,
    context: &impl ParseContext,
) -> Result<ConfigurationSource, Rejection> {
    let invalid = || {
        TextSearchConfigurationFailure::InvalidSource
            .problem("expected one PARSER or COPY identifier", None)
    };
    let [option] = syntax.options() else {
        return Err(invalid());
    };
    if option.is_array() {
        return Err(invalid());
    }
    let parts = match option.value() {
        Some(DeclarationOptionValue::Name(name)) => name.parts().to_vec(),
        Some(DeclarationOptionValue::Literal(Literal::String(name))) => vec![name.to_string()],
        _ => return Err(invalid()),
    };
    match option.key() {
        "parser" => Ok(ConfigurationSource::Parser(parts)),
        "copy" => {
            let name = postgres_local_name(&parts, context).map_err(|error| {
                TextSearchConfigurationFailure::from_name_error(
                    &error,
                    TextSearchConfigurationFailure::InvalidName,
                )
                .problem(error.to_string(), option.location())
            })?;
            expand_search_path_inst(context, &name, |key| context.text_search_configuration(key))
                .cloned()
                .map(ConfigurationSource::Copy)
                .ok_or_else(|| {
                    TextSearchConfigurationFailure::SourceNotFound.problem(
                        format!("text search configuration {name} does not exist"),
                        option.location(),
                    )
                })
        }
        _ => Err(invalid()),
    }
}
