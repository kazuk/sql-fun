//! PostgreSQL text search configuration declaration analysis and application.

use crate::{
    AstAndContextPair, StringSpan,
    ast::{DeclarationOption, DeclarationOptionValue, Literal, OptionDeclaration},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, MappingState, SemAst, TextSearchParserId,
        problem::CreationProblem,
        search_path::{
            DatabaseNameError, expand_search_path_inst, postgres_creation_schema,
            postgres_local_name,
        },
    },
};
use std::sync::atomic::{AtomicU64, Ordering};

/// Analysis-local identity of a single configuration publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TextSearchConfigurationId(u64);

/// Analyzed definition used to publish or update a PostgreSQL text search configuration.
#[derive(Clone, Debug)]
pub struct TextSearchConfigurationDefinition {
    id: TextSearchConfigurationId,
    mappings: MappingState,
    parser: TextSearchParserId,
}

impl TextSearchConfigurationDefinition {
    /// Mapping facts retained for subsequent schema statements.
    pub const fn mappings(&self) -> &MappingState {
        &self.mappings
    }

    pub(crate) const fn with_mappings(
        id: TextSearchConfigurationId,
        mappings: MappingState,
        parser: TextSearchParserId,
    ) -> Self {
        Self {
            id,
            mappings,
            parser,
        }
    }

    /// Parser used by the configuration.
    pub const fn parser(&self) -> TextSearchParserId {
        self.parser
    }

    /// Stable across catalog layers until the configuration is removed.
    pub const fn id(&self) -> TextSearchConfigurationId {
        self.id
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
    /// Expected PARSER or COPY options of one kind.
    InvalidSource,
    /// The named parser or source configuration was not found.
    SourceNotFound,
    /// A configuration already exists under the resolved name.
    AlreadyExists,
}

/// Analyzed PostgreSQL text search configuration declaration.
#[derive(Clone, Debug)]
pub struct CreateTextSearchConfiguration {
    name: Option<FullName>,
    requested: Vec<String>,
    sources: Vec<ConfigurationSource>,
    definition: Result<TextSearchConfigurationDefinition, TextSearchConfigurationFailure>,
}

impl CreateTextSearchConfiguration {
    /// Qualified creation target, when resolved.
    pub const fn name(&self) -> Option<&FullName> {
        self.name.as_ref()
    }

    /// Target as written, including unresolved names.
    pub fn requested(&self) -> &[String] {
        &self.requested
    }

    /// Analyzed source options in declaration order.
    pub fn sources(&self) -> &[ConfigurationSource] {
        &self.sources
    }

    /// Last supplied source, effective for an applicable declaration.
    pub fn source(&self) -> Option<&ConfigurationSource> {
        self.sources.last()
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
        let target = resolve_target(syntax, context);
        let name = target.as_ref().ok().cloned();
        let (sources, validation) = analyze_sources(syntax, context);
        let applicability = match (target, validation) {
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
            (Ok(target), Ok((parser, mappings))) => {
                finish_definition(&target, context, parser, mappings)
            }
        };
        let definition = match applicability {
            Ok(definition) => Ok(definition),
            Err((failure, problem)) => {
                context.report_analysis_problem(*problem)?;
                Err(failure)
            }
        };
        Ok(Self {
            name,
            requested: syntax.name().parts().to_vec(),
            sources,
            definition,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &OptionDeclaration,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let Some(definition) = statement.definition() {
            context = context.register_text_search_configuration(
                statement
                    .name()
                    .expect("applicable configuration has a name"),
                definition,
            );
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateTextSearchConfiguration(Box::new(statement)),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::Dialect,
        context::TextSearchConfigurationInfoRead,
        names::FullName,
        parse_statements,
        sem::{ConfigurationSource, SemAst, TextSearchConfigurationFailure},
        test_helpers::{create_cache_context, postgres},
    };

    #[rstest::rstest]
    #[case::bad_target(
        "absent",
        "original",
        TextSearchConfigurationFailure::MissingCreationSchema
    )]
    #[case::bad_copy("public", "missing", TextSearchConfigurationFailure::SourceNotFound)]
    #[case::both(
        "absent",
        "missing",
        TextSearchConfigurationFailure::MissingCreationSchema
    )]
    fn rejected_declarations_retain_independent_outcomes(
        #[case] schema: &str,
        #[case] source: &str,
        #[case] failure: TextSearchConfigurationFailure,
    ) -> testresult::TestResult {
        let context =
            postgres("CREATE TEXT SEARCH PARSER public.opaque (START = a, GETTOKEN = b, END = c, LEXTYPES = d);
                CREATE TEXT SEARCH CONFIGURATION public.original (PARSER = opaque);")?;
        let original = context
            .text_search_configuration(&FullName::with_schema("public", "original"))
            .unwrap()
            .id();
        let sql =
            format!("CREATE TEXT SEARCH CONFIGURATION {schema}.attempt (COPY = public.{source})");
        let syntax = parse_statements(&sql, Dialect::postgres())
            .next()
            .unwrap()?;
        let result = SemAst::apply_ast_node(syntax.node(), context, &mut create_cache_context())?;
        let SemAst::CreateTextSearchConfiguration(statement) = result.ast() else {
            panic!("expected configuration")
        };
        assert_eq!(statement.requested(), [schema, "attempt"]);
        let target = FullName::with_schema(schema, "attempt");
        assert_eq!(
            statement.name(),
            if schema == "public" {
                Some(&target)
            } else {
                None
            }
        );
        assert_eq!(statement.failure(), Some(failure));
        let Some(ConfigurationSource::Copy(copy)) = statement.source() else {
            panic!("expected COPY")
        };
        assert_eq!(copy.requested(), ["public", source]);
        assert_eq!(
            copy.resolution(),
            if source == "original" {
                Ok(original)
            } else {
                Err(TextSearchConfigurationFailure::SourceNotFound)
            }
        );
        assert!(statement.definition().is_none());
        assert!(
            result
                .into_context()
                .text_search_configuration(&target)
                .is_none()
        );
        Ok(())
    }
}

type Rejection = (TextSearchConfigurationFailure, Box<AnalysisProblem>);

fn resolve_target(
    syntax: &OptionDeclaration,
    context: &impl ParseContext,
) -> Result<FullName, Rejection> {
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
    Ok(target.replace_schema(&schema))
}

fn finish_definition(
    name: &FullName,
    context: &impl ParseContext,
    parser: TextSearchParserId,
    mappings: MappingState,
) -> Result<TextSearchConfigurationDefinition, Rejection> {
    if context.text_search_configuration(name).is_some() {
        let span = context.get_span().copied().unwrap_or_default();
        return Err((
            TextSearchConfigurationFailure::AlreadyExists,
            Box::new(AnalysisProblem::creation(CreationProblem::named(
                name,
                "text search configuration",
                &span,
            ))),
        ));
    }
    Ok(TextSearchConfigurationDefinition {
        id: TextSearchConfigurationId::allocate(),
        mappings,
        parser,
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

impl TextSearchConfigurationId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("configuration identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Declaration-time input, independent of the resulting catalog entry.
#[derive(Clone, Debug)]
pub enum ConfigurationSource {
    /// Requested PARSER source and its completed lookup.
    Parser(ConfigurationParser),
    /// Requested COPY source and its completed lookup.
    Copy(ConfigurationCopy),
}

/// A PARSER request, including unsuccessful lookups.
#[derive(Clone, Debug)]
pub struct ConfigurationParser {
    requested: Vec<String>,
    resolution: Result<TextSearchParserId, TextSearchConfigurationFailure>,
}

impl ConfigurationParser {
    /// Supplied identifier components.
    pub fn requested(&self) -> &[String] {
        &self.requested
    }

    /// Parser selected during analysis or the lookup failure.
    pub const fn resolution(&self) -> Result<TextSearchParserId, TextSearchConfigurationFailure> {
        self.resolution
    }
}

/// A COPY request, including unsuccessful lookups.
#[derive(Clone, Debug)]
pub struct ConfigurationCopy {
    requested: Vec<String>,
    resolution: Result<TextSearchConfigurationId, TextSearchConfigurationFailure>,
}

impl ConfigurationCopy {
    /// Supplied identifier components.
    pub fn requested(&self) -> &[String] {
        &self.requested
    }

    /// Publication selected during analysis or the lookup failure.
    pub const fn resolution(
        &self,
    ) -> Result<TextSearchConfigurationId, TextSearchConfigurationFailure> {
        self.resolution
    }
}

fn analyze_sources(
    syntax: &OptionDeclaration,
    context: &impl ParseContext,
) -> (
    Vec<ConfigurationSource>,
    Result<ConfigurationInput, Rejection>,
) {
    let mut input = None;
    let mut sources = Vec::new();
    let mut first_error = None;
    for option in syntax.options() {
        let Some(parts) = identifier(option) else {
            first_error.get_or_insert_with(|| invalid_source(option.location()));
            continue;
        };
        let (source, resolved) = match option.key() {
            "parser" => analyze_parser_source(parts, option.location(), context),
            "copy" => analyze_copy_source(parts, option.location(), context),
            _ => {
                first_error.get_or_insert_with(|| invalid_source(option.location()));
                continue;
            }
        };
        match resolved {
            Ok(resolved) => input = Some(resolved),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
        sources.push(source);
    }
    let has_parser = sources
        .iter()
        .any(|source| matches!(source, ConfigurationSource::Parser(_)));
    let has_copy = sources
        .iter()
        .any(|source| matches!(source, ConfigurationSource::Copy(_)));
    if has_parser == has_copy {
        first_error.get_or_insert_with(|| invalid_source(None));
    }
    let validation = match first_error {
        Some(error) => Err(error),
        None => Ok(input.expect("validated source supplies a parser")),
    };
    (sources, validation)
}

type ConfigurationInput = (TextSearchParserId, MappingState);
type AnalyzedSource = (ConfigurationSource, Result<ConfigurationInput, Rejection>);

fn analyze_parser_source(
    requested: &[String],
    location: Option<StringSpan>,
    context: &impl ParseContext,
) -> AnalyzedSource {
    let parser = resolve_source(requested, location, context, "text search parser", |name| {
        context.text_search_parser(name)
    });
    let resolution = parser
        .as_ref()
        .map(|parser| parser.id())
        .map_err(|error| error.0);
    (
        ConfigurationSource::Parser(ConfigurationParser {
            requested: requested.to_vec(),
            resolution,
        }),
        parser.map(|parser| (parser.id(), MappingState::default())),
    )
}

fn analyze_copy_source(
    requested: &[String],
    location: Option<StringSpan>,
    context: &impl ParseContext,
) -> AnalyzedSource {
    let source = resolve_source(
        requested,
        location,
        context,
        "text search configuration",
        |name| context.text_search_configuration(name),
    );
    let resolution = source
        .as_ref()
        .map(|source| source.id())
        .map_err(|error| error.0);
    (
        ConfigurationSource::Copy(ConfigurationCopy {
            requested: requested.to_vec(),
            resolution,
        }),
        source.map(|source| (source.parser(), source.mappings().clone())),
    )
}

fn invalid_source(location: Option<StringSpan>) -> Rejection {
    TextSearchConfigurationFailure::InvalidSource
        .problem("specify PARSER or COPY, without mixing them", location)
}

fn identifier(option: &DeclarationOption) -> Option<&[String]> {
    if option.is_array() {
        return None;
    }
    match option.value()? {
        DeclarationOptionValue::Name(name) => Some(name.parts()),
        DeclarationOptionValue::Literal(Literal::String(name)) => Some(std::slice::from_ref(name)),
        _ => None,
    }
}

fn resolve_source<T>(
    parts: &[String],
    location: Option<StringSpan>,
    context: &impl ParseContext,
    kind: &str,
    getter: impl Fn(&FullName) -> Option<T>,
) -> Result<T, Rejection> {
    let name = postgres_local_name(parts, context).map_err(|error| {
        TextSearchConfigurationFailure::from_name_error(
            &error,
            TextSearchConfigurationFailure::InvalidName,
        )
        .problem(error.to_string(), location)
    })?;
    expand_search_path_inst(context, &name, getter).ok_or_else(|| {
        TextSearchConfigurationFailure::SourceNotFound
            .problem(format!("{kind} {name} does not exist"), location)
    })
}
