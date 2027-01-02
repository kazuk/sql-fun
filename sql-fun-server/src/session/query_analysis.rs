//! Query-local analysis over a retained schema; no catalog discovery or inference solver.

use crate::{
    InitializedSchema,
    cte_realization::{RealizedCteQuery, realize_cte_catalog},
    session::facade::Session,
};
use ::sql_fun_core::{
    DiagnosticPresentation, PlaceholderedSql, ResolvedCteCatalog,
    analysis_problem::QueryAnalysisStage,
};
use ::sql_fun_server_api::{
    Collection, SqlFunServerApiError,
    payloads::{
        AnalysisProbrem, AnalyzeQueryArgs, AnalyzeQueryItem, AnalyzeQueryResponse,
        CollectionHandle, ColumnAccess, DiagnosticSeverity, Nullability, ObjectKind,
        ParameterDescribe, QueryKind, RelationName, ResultSetColumn, StatementByteRange, TextSpan,
        TypeReference,
    },
};
use ::sql_fun_sqlast::{
    CacheContext,
    ast::{Dialect, Statement},
    context::{
        BaseParseContext, FrozenBaseContext, ParameterTypeHintWrite, ParseContext,
        SchemaFileContext,
    },
    names::SchemaName,
    parse_statements,
    sem::{
        AnalysisProblem, DeprecatedObservations, QueryMetadata, SemAst, TypeReference as SqlType,
        WildcardExpansionCollection,
    },
};

use std::path::{Path, PathBuf};

struct QuerySource {
    text: String,
    path: PathBuf,
}

impl QuerySource {
    fn from_request(args: &AnalyzeQueryArgs) -> Result<Self, SqlFunServerApiError> {
        let input = args.query();
        if let Some(text) = input.text() {
            Ok(Self {
                text: text.to_owned(),
                path: PathBuf::from("<query>"),
            })
        } else if let Some(path) = input.file() {
            let text = std::fs::read_to_string(path)
                .map_err(|error| SqlFunServerApiError::new_unexpected(&error.to_string()))?;
            Ok(Self {
                text,
                path: path.to_path_buf(),
            })
        } else {
            Err(SqlFunServerApiError::invalid_analysis_input(
                "URL query input is not supported",
            ))
        }
    }
}

/// Binding metadata shared across all statements in an explicitly supplied input.
struct Bindings {
    names: Vec<String>,
    hints: Vec<Option<String>>,
}

impl Bindings {
    fn type_hints(&self) -> Vec<Option<&str>> {
        self.hints.iter().map(Option::as_deref).collect()
    }

    fn from_query(query: &PlaceholderedSql) -> Result<Self, String> {
        let mut names = Vec::new();
        query.append_parameter_order(&mut names);
        let mut hints = Vec::new();
        for name in &names {
            let mut hint: Option<String> = None;
            for (_, occurrences) in query
                .parameters()
                .filter(|(parameter, _)| *parameter == name)
            {
                for occurrence in occurrences {
                    let next = occurrence.hint_value();
                    if hint.as_deref().is_some_and(|previous| previous != next) {
                        return Err(format!("conflicting SQL type hints for {name:?}"));
                    }
                    hint = Some(next.to_owned());
                }
            }
            hints.push(hint);
        }
        Ok(Self {
            names: names
                .into_iter()
                .map(|name| name.as_str().to_owned())
                .collect(),
            hints,
        })
    }
    fn from_realized(query: &RealizedCteQuery) -> Self {
        Self {
            names: query
                .bindings()
                .iter()
                .map(|binding| binding.name().as_str().to_owned())
                .collect(),
            hints: query.bindings().type_hints(),
        }
    }
    fn render(&self, query: &PlaceholderedSql, dialect: Dialect) -> Result<String, String> {
        if !self.names.is_empty() && dialect == Dialect::postgres() {
            for token in query
                .tokens()
                .filter(|token| token.parameter_name().is_none())
            {
                let text = PlaceholderedSql::from_tokens(vec![token.clone()]).encode();
                if let Ok(tokens) = ::sql_fun_sqlast::PostgresDialect::scan(&text) {
                    for token in &tokens {
                        let value = &text[usize::try_from(token.get_start())
                            .expect("scanner start is nonnegative")
                            ..usize::try_from(token.get_end())
                                .expect("scanner end is nonnegative")];
                        if value
                            .strip_prefix('$')
                            .is_some_and(|number| number.parse::<u32>().is_ok())
                        {
                            return Err("named and native numbered parameters cannot share an input binding order".to_owned());
                        }
                    }
                }
            }
        }
        let names: Vec<_> = self
            .names
            .iter()
            .map(|name| ::sql_fun_core::ParameterName::from(name.as_str()))
            .collect();
        dialect
            .render_placeholdered_sql(query, &names.iter().collect::<Vec<_>>())
            .map_err(|error| error.to_string())
    }
    fn spans(&self, query: &PlaceholderedSql, dialect: Dialect) -> Result<SourceMap, String> {
        let mut map = SourceMap::default();
        for token in query.tokens() {
            let piece = PlaceholderedSql::from_tokens(vec![token.clone()]);
            let original = piece.encode();
            let rendered = self.render(&piece, dialect)?;
            let parameter = if let Some(name) = token.parameter_name() {
                self.names
                    .iter()
                    .position(|value| value == name.as_str())
                    .map(|slot| u32::try_from(slot + 1).expect("SQL parameter slot fits u32"))
            } else {
                None
            };
            map.push(&original, &rendered, parameter);
        }
        Ok(map)
    }
    fn name(&self, index: u32) -> String {
        // Invalid native $0 is diagnosed by SQLAST; it has no application binding.
        if index == 0 {
            return "$0".to_owned();
        }
        self.names
            .get(index as usize - 1)
            .cloned()
            .unwrap_or_else(|| format!("${index}"))
    }
}

#[derive(Default)]
struct SourceMap {
    original: String,
    rendered: String,
    segments: Vec<SourceSegment>,
    expanded: bool,
}
struct SourceSegment {
    original_start: usize,
    original_end: usize,
    rendered_start: usize,
    rendered_end: usize,
    parameter: Option<u32>,
}
impl SourceMap {
    fn push(&mut self, original: &str, rendered: &str, parameter: Option<u32>) {
        let segment = SourceSegment {
            original_start: self.original.len(),
            original_end: self.original.len() + original.len(),
            rendered_start: self.rendered.len(),
            rendered_end: self.rendered.len() + rendered.len(),
            parameter,
        };
        self.original.push_str(original);
        self.rendered.push_str(rendered);
        self.segments.push(segment);
    }
    fn original_offset(&self, offset: usize) -> usize {
        for segment in &self.segments {
            if offset >= segment.rendered_start && offset <= segment.rendered_end {
                if offset == segment.rendered_end {
                    return segment.original_end;
                }
                if segment.parameter.is_some() {
                    return segment.original_start;
                }
                return segment.original_start + offset - segment.rendered_start;
            }
        }
        self.original.len()
    }
    fn statement_span(&self, statement: &Statement) -> TextSpan {
        TextSpan::from_offsets(
            &self.original,
            self.original_offset(statement.span().offset()),
            self.original_offset(statement.span().offset() + statement.span().len()),
        )
    }
    fn parameter_spans(&self, statement: &Statement, index: u32) -> Vec<TextSpan> {
        let start = statement.span().offset();
        let end = start + statement.span().len();
        let mut spans = Vec::new();
        for segment in &self.segments {
            if segment.parameter == Some(index)
                && segment.rendered_start >= start
                && segment.rendered_end <= end
            {
                spans.push(TextSpan::from_offsets(
                    &self.original,
                    segment.original_start,
                    segment.original_end,
                ));
            }
        }
        // The dialect parser's scanner identifies native numbered parameters,
        // excluding literals/comments without a second SQL lexer.
        if let Ok(tokens) = ::sql_fun_sqlast::PostgresDialect::scan(&self.rendered[start..end]) {
            for token in &tokens {
                let from = start
                    + usize::try_from(token.get_start()).expect("scanner start is nonnegative");
                let to =
                    start + usize::try_from(token.get_end()).expect("scanner end is nonnegative");
                if self.rendered.get(from..to) == Some(format!("${index}").as_str())
                    && !self.segments.iter().any(|segment| {
                        segment.parameter.is_some()
                            && from >= segment.rendered_start
                            && to <= segment.rendered_end
                    })
                {
                    spans.push(TextSpan::from_offsets(
                        &self.original,
                        self.original_offset(from),
                        self.original_offset(to),
                    ));
                }
            }
        }
        spans
    }
}

#[derive(Default)]
struct QueryResult {
    span: Option<TextSpan>,
    kind: Option<QueryKind>,
    sql: Option<String>,
    complete: bool,
    problems: Vec<AnalysisProbrem>,
    parameters: Vec<ParameterDescribe>,
    columns: Vec<ResultSetColumn>,
    accesses: Vec<ColumnAccess>,
    // #1087 consumes these effective expectations and emitted-diagnostic observations.
    lint_observations: DeprecatedObservations,
}

impl QueryResult {
    fn failure(
        stage: QueryAnalysisStage,
        message: &str,
        source: &QuerySource,
        dialect: ::sql_fun_core::SqlDialect,
    ) -> Self {
        Self {
            span: None,
            kind: None,
            sql: None,
            complete: false,
            problems: vec![diagnostic(
                &AnalysisProblem::query_analysis(stage, message),
                &source.path,
                Some(&source.text),
                dialect,
                0,
            )],
            parameters: Vec::new(),
            columns: Vec::new(),
            accesses: Vec::new(),
            lint_observations: DeprecatedObservations::default(),
        }
    }
    fn parse_failure(
        error: &::sql_fun_sqlast::ParseStatementError,
        source: &QuerySource,
        schema: &InitializedSchema,
        mapping: &SourceMap,
    ) -> Self {
        let start = error.span().offset();
        let end = start + error.span().len();
        let stage = if error.is_syntax() {
            QueryAnalysisStage::parse()
        } else {
            QueryAnalysisStage::statement()
        };
        let dialect = schema.base_context().catalog().metadata().sql_dialect();
        let mut result = Self::failure(stage, &error.to_string(), source, dialect);
        let original_start = mapping.original_offset(start);
        let original_end = mapping.original_offset(end);
        result.span = Some(TextSpan::from_offsets(
            &mapping.original,
            original_start,
            original_end,
        ));
        if !error.is_syntax() {
            result.kind = Some(classify_kind(error.statement_kind()));
        }
        result.problems = vec![diagnostic(
            &AnalysisProblem::query_analysis(stage, &error.to_string()),
            &source.path,
            Some(&mapping.original[original_start..original_end]),
            dialect,
            original_start,
        )];
        result
    }

    fn report(&mut self, input: &StatementAnalysis<'_>, stage: QueryAnalysisStage, error: &str) {
        self.problems.push(input.diagnostic(stage, error));
    }

    fn clear_output(
        &mut self,
        input: &StatementAnalysis<'_>,
        stage: QueryAnalysisStage,
        error: &str,
    ) {
        self.sql = None;
        self.report(input, stage, error);
    }

    fn for_statement(statement: &Statement, mapping: &SourceMap) -> Self {
        Self {
            span: Some(mapping.statement_span(statement)),
            kind: Some(query_kind(statement)),
            ..Self::default()
        }
    }
}

/// Coordinates query-local output preparation without replacing the shared parse context.
struct StatementAnalysis<'a> {
    statement: &'a Statement,
    bindings: &'a Bindings,
    source: &'a QuerySource,
    schema: &'a InitializedSchema,
    mapping: &'a SourceMap,
}

impl<'a> StatementAnalysis<'a> {
    const fn new(
        statement: &'a Statement,
        bindings: &'a Bindings,
        source: &'a QuerySource,
        schema: &'a InitializedSchema,
        mapping: &'a SourceMap,
    ) -> Self {
        Self {
            statement,
            bindings,
            source,
            schema,
            mapping,
        }
    }

    fn run(
        &self,
        mut context: SchemaFileContext,
        expand_asterisk: bool,
        analyze_access: bool,
        cache_context: &mut CacheContext,
        lint_configuration: &::sql_fun_core::LintConfigurations,
    ) -> (QueryResult, SchemaFileContext) {
        let mut result = QueryResult::for_statement(self.statement, self.mapping);
        context.clear_statement_analysis();
        context.set_diagnostic_source(self.statement_text());
        context.set_statement_span(*self.statement.span());
        let hints = self.bindings.type_hints();
        if let Err(error) = context.setup_typehinting(&hints) {
            result.report(self, QueryAnalysisStage::hint(), &error.to_string());
            return (result, context);
        }
        match self.statement.deparse_sql(self.statement.dialect()) {
            Ok(sql) => result.sql = Some(sql),
            Err(error) => result.report(self, QueryAnalysisStage::deparse(), &error.to_string()),
        }
        if expand_asterisk && result.sql.is_none() && !analyze_access {
            return (result, context);
        }
        // Imported catalog CTEs need one projection coordinate space. Keep the
        // original expression spans for diagnostics and query/parameter mapping.
        let mut output = match self.prepare_output(&result, expand_asterisk) {
            Ok(output) => output,
            Err(error) if analyze_access => {
                result.clear_output(self, QueryAnalysisStage::parse(), &error);
                None
            }
            Err(error) => {
                return (
                    self.output_failure(result, QueryAnalysisStage::parse(), &error),
                    context,
                );
            }
        };
        let statement = output.as_ref().unwrap_or(self.statement);
        // The analyzer consumes its context even on fatal errors.
        let catalog = context.retain_catalog();
        let context = match SemAst::from_ast(statement, context, cache_context) {
            Ok(pair) => self.complete(
                &mut result,
                pair,
                output.as_mut(),
                analyze_access,
                lint_configuration,
            ),
            Err(error) => {
                result.report(self, QueryAnalysisStage::analysis(), &error.to_string());
                request_context(self.source, self.schema, &catalog, lint_configuration, None)
            }
        };
        (result, context)
    }

    fn statement_text(&self) -> &str {
        let span = self.statement.span();
        &self.mapping.rendered[span.offset()..span.offset() + span.len()]
    }

    fn prepare_output(
        &self,
        result: &QueryResult,
        enabled: bool,
    ) -> Result<Option<Statement>, String> {
        if !enabled {
            return Ok(None);
        }
        let Some(sql) = result.sql.as_deref() else {
            return Err("query could not be rendered for wildcard expansion".to_owned());
        };
        prepare_output_statement(self.statement, sql, self.mapping.expanded).map(Some)
    }

    fn complete(
        &self,
        result: &mut QueryResult,
        mut pair: ::sql_fun_sqlast::AstAndContextPair<SchemaFileContext>,
        output: Option<&mut Statement>,
        analyze_access: bool,
        configuration: &::sql_fun_core::LintConfigurations,
    ) -> SchemaFileContext {
        if self.schema.has_project_schema() {
            match pair.lint_deprecated() {
                Ok(observations) => result.lint_observations = observations,
                Err(error) => {
                    result.report(self, QueryAnalysisStage::analysis(), &error.to_string());
                }
            }
        }
        if let Some(accesses) = collect_requested_accesses(analyze_access, || {
            ::sql_fun_sqlast::sem::QueryAccess::from_statement(pair.context(), pair.ast())
        }) {
            match accesses {
                Ok(accesses) => result.describe_accesses(&accesses),
                Err(error) => {
                    result.report(self, QueryAnalysisStage::analysis(), &error.to_string());
                }
            }
        }
        if let Some(output) = output {
            let expansions = pair.context().analysis_state().wildcard_expansions();
            match rewrite_executable_sql(output, expansions, pair.context()) {
                Ok(sql) => result.sql = Some(sql),
                Err(error) => result.clear_output(self, QueryAnalysisStage::deparse(), &error),
            }
        }
        result.describe(
            pair,
            self.bindings,
            self.source,
            self.statement,
            self.mapping,
            configuration,
        )
    }

    fn output_failure(
        &self,
        mut result: QueryResult,
        stage: QueryAnalysisStage,
        error: &str,
    ) -> QueryResult {
        result.clear_output(self, stage, error);
        result
    }

    fn diagnostic(&self, stage: QueryAnalysisStage, error: &str) -> AnalysisProbrem {
        let source = if self.mapping.expanded {
            None
        } else {
            Some(self.statement_text())
        };
        diagnostic(
            &AnalysisProblem::query_analysis(stage, error),
            &self.source.path,
            source,
            self.schema
                .base_context()
                .catalog()
                .metadata()
                .sql_dialect(),
            self.statement.span().offset(),
        )
    }
}

/// Preserve diagnostic anchors while giving imported projections one coordinate space.
fn prepare_output_statement(
    statement: &Statement,
    sql: &str,
    expanded: bool,
) -> Result<Statement, String> {
    let mut output = statement.clone();
    if expanded {
        let parsed = parse_realized_statement(sql, statement.dialect())?;
        output
            .synchronize_target_locations(parsed)
            .map_err(|error| error.to_string())?;
    }
    Ok(output)
}

/// Render executable SQL only after the checked mutation has completed.
fn rewrite_executable_sql(
    statement: &mut Statement,
    expansions: &WildcardExpansionCollection,
    context: &impl ParseContext,
) -> Result<String, String> {
    expansions
        .rewrite(statement, context)
        .map_err(|error| error.to_string())?;
    statement
        .deparse_sql(statement.dialect())
        .map_err(|error| error.to_string())
}

/// Re-establish parser locations after structural catalog CTE insertion.
fn parse_realized_statement(sql: &str, dialect: Dialect) -> Result<Statement, String> {
    let mut statements = parse_statements(sql, dialect);
    let Some(statement) = statements.next() else {
        return Err("deparsed query has no statement".to_owned());
    };
    let statement = statement.map_err(|error| error.to_string())?;
    if statements.next().is_some() {
        return Err("deparsed query must contain exactly one statement".to_owned());
    }
    Ok(statement)
}

impl QueryResult {
    fn describe(
        &mut self,
        pair: ::sql_fun_sqlast::AstAndContextPair<SchemaFileContext>,
        bindings: &Bindings,
        source: &QuerySource,
        statement: &Statement,
        mapping: &SourceMap,
        configuration: &::sql_fun_core::LintConfigurations,
    ) -> SchemaFileContext {
        let dialect = pair.context().as_catalog().metadata().sql_dialect();
        let text = &mapping.rendered
            [statement.span().offset()..statement.span().offset() + statement.span().len()];
        let diagnostic_source = if mapping.expanded { None } else { Some(text) };

        self.describe_columns(pair.ast(), pair.context());
        let mut context = pair.into_context();
        if let Err(error) = QueryMetadata::report_unresolved_parameters(&mut context) {
            self.problems.push(diagnostic(
                &AnalysisProblem::query_analysis(
                    QueryAnalysisStage::analysis(),
                    &error.to_string(),
                ),
                &source.path,
                diagnostic_source,
                dialect,
                statement.span().offset(),
            ));
        }
        // A conflicting use can leave the first selected binding visible.
        let mut typed = !context
            .problems()
            .iter()
            .any(|problem| matches!(problem, AnalysisProblem::ParameterConstraint(_)));
        for parameter in context.parameter_constraints().iter() {
            let ty = named_type(parameter.binding_type().as_ref(), &context);
            typed &= ty.is_some();
            self.parameters.push(ParameterDescribe::new(
                &bindings.name(parameter.position()),
                parameter.position(),
                ty,
                mapping.parameter_spans(statement, parameter.position()),
            ));
        }
        for (index, problem) in context.problems().iter().enumerate() {
            if mapping.expanded {
                self.problems.push(
                    AnalysisProbrem::new(
                        problem.code(),
                        DiagnosticSeverity::from(configuration.diagnostic_severity(problem)),
                        &source.path,
                        None,
                    )
                    .with_semantic_problem(problem),
                );
            } else {
                let span = problem
                    .statement_relative_span()
                    .map(|span| StatementByteRange::new(span.offset(), span.len()));
                self.problems.push(
                    AnalysisProbrem::new(
                        problem.code(),
                        DiagnosticSeverity::from(configuration.diagnostic_severity(problem)),
                        &source.path,
                        span,
                    )
                    .with_presentation(context.diagnostic_presentations()[index].as_ref()),
                );
            }
        }
        self.complete = typed
            && self.sql.is_some()
            && self
                .columns
                .iter()
                .all(|column| column.column_type().is_some());
        context
    }

    fn describe_columns(
        &mut self,
        ast: &::sql_fun_sqlast::sem::SemAst,
        context: &impl ParseContext,
    ) {
        if let Some(columns) = ast.result_columns() {
            for ordinal in 0..columns.len() {
                let column = columns
                    .get_column_at(ordinal)
                    .expect("column within length");
                self.columns.push(ResultSetColumn::new(
                    u32::try_from(ordinal).expect("SQL result ordinal fits u32"),
                    &column
                        .column_name()
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    named_type(column.col_type().as_ref(), context),
                    Nullability::from_not_null(*column.is_not_null()),
                ));
            }
        }
    }

    fn describe_accesses(&mut self, accesses: &::sql_fun_sqlast::sem::QueryAccess) {
        for access in accesses.records() {
            let object = if access.relation_kind().is_table() {
                ObjectKind::table()
            } else if access.relation_kind().is_materialized_view() {
                ObjectKind::materialized_view()
            } else if access.relation_kind().is_view() {
                ObjectKind::view()
            } else {
                ObjectKind::function()
            };
            let name = access.relation();
            let relation = RelationName::new(
                name.catalog()
                    .map(::sql_fun_sqlast::names::CatalogName::as_str),
                name.schema()
                    .map(::sql_fun_sqlast::names::SchemaName::as_str),
                name.name().as_str(),
            );
            self.accesses.push(ColumnAccess::new(
                *access.access_kind(),
                object,
                &relation,
                access
                    .column_name()
                    .as_ref()
                    .map(::sql_fun_sqlast::names::ColumnName::as_str),
            ));
        }
    }
}

fn named_type(ty: Option<&SqlType>, context: &impl ParseContext) -> Option<TypeReference> {
    let ty = ty?;
    if ty.is_dynamic() {
        return None;
    }
    let name = ty.reported_name(context)?;
    Some(TypeReference::new(
        name.schema().map_or("", |schema| schema.as_str()),
        &name.local_name(),
        ty.is_array() == Some(true),
    ))
}

const fn query_kind(statement: &Statement) -> QueryKind {
    classify_kind(Some(statement.kind()))
}

const fn classify_kind(kind: Option<::sql_fun_sqlast::ast::StatementKind>) -> QueryKind {
    use ::sql_fun_sqlast::ast::StatementKind;
    match kind {
        Some(StatementKind::Query) => QueryKind::Select,
        Some(StatementKind::Insert) => QueryKind::Insert,
        Some(StatementKind::Update) => QueryKind::Update,
        Some(StatementKind::Delete) => QueryKind::Delete,
        Some(StatementKind::Merge) => QueryKind::Merge,
        Some(StatementKind::Truncate) => QueryKind::Truncate,
        _ => QueryKind::Other,
    }
}

fn diagnostic(
    problem: &AnalysisProblem,
    path: &Path,
    source: Option<&str>,
    dialect: ::sql_fun_core::SqlDialect,
    offset: usize,
) -> AnalysisProbrem {
    let span = problem
        .statement_relative_span()
        .map(|span| StatementByteRange::new(span.offset(), span.len()));
    if let Some(source) = source {
        let presentation = DiagnosticPresentation::new(problem, source, dialect, offset);
        AnalysisProbrem::new(
            problem.code(),
            DiagnosticSeverity::from(problem.severity()),
            path,
            span,
        )
        .with_presentation(Some(&presentation))
    } else {
        AnalysisProbrem::new(
            problem.code(),
            DiagnosticSeverity::from(problem.severity()),
            path,
            None,
        )
        .with_semantic_problem(problem)
    }
}

fn request_context(
    source: &QuerySource,
    schema: &InitializedSchema,
    base: &FrozenBaseContext,
    lint_configuration: &::sql_fun_core::LintConfigurations,
    initial_search_path: Option<&[SchemaName]>,
) -> SchemaFileContext {
    fn initialize<C: ParseContext>(mut context: C, path: Option<&[SchemaName]>) -> C {
        if let Some(path) = path {
            context.set_search_path(path);
        }
        context
    }

    let mut context = SchemaFileContext::new(
        &source.path,
        base,
        base.get_args(),
        base.catalog().metadata(),
    );
    if schema.has_project_schema() {
        context.set_lint_configuration(lint_configuration);
    }
    initialize(context, initial_search_path)
}

fn prepare_cte_analysis(
    query: &PlaceholderedSql,
    catalog: &ResolvedCteCatalog,
    dialect: Dialect,
) -> Result<(RealizedCteQuery, Bindings, SourceMap), String> {
    let realized =
        realize_cte_catalog(query, catalog, dialect).map_err(|error| error.to_string())?;
    let bindings = Bindings::from_realized(&realized);
    catalog.try_map_cte_queries(|_, query| bindings.render(query, dialect))?;
    // Spans of the realized AST refer to the rendered base input.
    let mut mapping = bindings.spans(query, dialect)?;
    mapping.expanded = true;
    Ok((realized, bindings, mapping))
}

fn analyze(
    args: &AnalyzeQueryArgs,
    source: &QuerySource,
    schema: &InitializedSchema,
    expand_asterisk: bool,
    cache_context: &mut CacheContext,
    lint_configuration: &::sql_fun_core::LintConfigurations,
) -> Vec<QueryResult> {
    let base = schema.base_context();
    let dialect = Dialect::from(base.catalog().metadata());
    let mut context = request_context(
        source,
        schema,
        base,
        lint_configuration,
        Some(schema.search_path()),
    );
    let fail = |stage: QueryAnalysisStage, message: &str| {
        vec![QueryResult::failure(
            stage,
            message,
            source,
            schema.base_context().catalog().metadata().sql_dialect(),
        )]
    };
    let query = PlaceholderedSql::from_query(&source.text);
    if let Some(catalog) = args.resolved_cte_catalog() {
        let ctes = catalog
            .try_map_cte_queries(|_, _| Ok::<_, std::convert::Infallible>(()))
            .expect("infallible inspection");
        if !ctes.is_empty() {
            let (realized, bindings, mapping) = match prepare_cte_analysis(&query, catalog, dialect)
            {
                Ok(prepared) => prepared,
                Err(error) => return fail(QueryAnalysisStage::realization(), &error),
            };
            let (result, _) =
                StatementAnalysis::new(realized.statement(), &bindings, source, schema, &mapping)
                    .run(
                        context,
                        expand_asterisk,
                        *args.analyze_access(),
                        cache_context,
                        lint_configuration,
                    );
            return vec![result];
        }
    }
    let bindings = match Bindings::from_query(&query) {
        Ok(bindings) => bindings,
        Err(error) => {
            return fail(QueryAnalysisStage::hint(), &error);
        }
    };
    let mapping = match bindings.spans(&query, dialect) {
        Ok(mapping) => mapping,
        Err(error) => {
            return fail(QueryAnalysisStage::realization(), &error);
        }
    };
    let mut statements = parse_statements(&mapping.rendered, dialect).peekable();
    let first = statements.next();
    let multiple = statements.peek().is_some();
    let mut results = Vec::new();
    for statement in first.into_iter().chain(statements) {
        let result = match statement {
            Ok(statement) => {
                // A multi-statement catalog can change between analyses.
                let mut statement_cache;
                let cache = if multiple {
                    statement_cache = CacheContext::new();
                    &mut statement_cache
                } else {
                    &mut *cache_context
                };
                let analysis =
                    StatementAnalysis::new(&statement, &bindings, source, schema, &mapping);
                let (result, next_context) = analysis.run(
                    context,
                    expand_asterisk,
                    *args.analyze_access(),
                    cache,
                    lint_configuration,
                );
                context = next_context;
                result
            }
            Err(error) => QueryResult::parse_failure(&error, source, schema, &mapping),
        };
        results.push(result);
    }
    results
}

impl Session<'_, '_> {
    pub(super) fn analyze_query(
        &mut self,
        args: &AnalyzeQueryArgs,
    ) -> Result<AnalyzeQueryResponse, SqlFunServerApiError> {
        let schema = self
            .context(args.context_handle())
            .ok_or_else(SqlFunServerApiError::invalid_context_handle)?;
        let configuration = self.lint_configuration(args.context_handle())?;
        let source = QuerySource::from_request(args)?;
        let results = analyze(
            args,
            &source,
            schema,
            self.expand_asterisk(args.context_handle()),
            self.cache_context(args.context_handle()),
            &configuration,
        );
        for result in &results {
            self.observe_lints(args.context_handle(), &result.lint_observations);
        }
        let mut handles = Vec::new();
        let response = (|| {
            let mut items = Vec::new();
            for result in results {
                items.push(AnalyzeQueryItem::new(
                    result.span,
                    result.kind,
                    result.sql,
                    result.complete,
                    self.query_page(result.problems, &mut handles)?,
                    self.query_page(result.parameters, &mut handles)?,
                    self.query_page(result.columns, &mut handles)?,
                    self.query_page(result.accesses, &mut handles)?,
                ));
            }
            Ok(AnalyzeQueryResponse::new(
                self.query_page(items, &mut handles)?,
            ))
        })();
        if response.is_err() {
            for handle in handles {
                self.release_collection(
                    &::sql_fun_server_api::payloads::ReleaseCollectionArgs::new(&handle),
                )?;
            }
        }
        response
    }

    pub(super) fn query_page<T: ::serde::Serialize + ::serde::de::DeserializeOwned>(
        &mut self,
        items: Vec<T>,
        handles: &mut Vec<CollectionHandle>,
    ) -> Result<Collection<T>, SqlFunServerApiError> {
        // The registry owns immutable JSON items; nested handles are assigned exactly once.
        let values = items
            .into_iter()
            .map(::serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| SqlFunServerApiError::new_unexpected(&error.to_string()))?;
        let handle = self.register_collection(values, Vec::len, Clone::clone)?;
        handles.push(handle.clone());
        let page = self.read_collection(
            &::sql_fun_server_api::payloads::ReadCollectionArgs::new(&handle, 0, None),
        )?;
        ::serde_json::from_value(page)
            .map_err(|error| SqlFunServerApiError::new_unexpected(&error.to_string()))
    }
}

// Keep the actual traversal behind request intent, including its allocation cost.
fn collect_requested_accesses(
    requested: bool,
    collect: impl FnOnce() -> Result<
        ::sql_fun_sqlast::sem::QueryAccess,
        ::sql_fun_sqlast::sem::AnalysisError,
    >,
) -> Option<Result<::sql_fun_sqlast::sem::QueryAccess, ::sql_fun_sqlast::sem::AnalysisError>> {
    if requested { Some(collect()) } else { None }
}

#[cfg(test)]
mod test_access_invocation {
    use crate::session::query_analysis::collect_requested_accesses;

    #[test]
    fn default_and_false_never_invoke_the_collector() {
        let omitted = ::serde_json::json!({"context_handle":"c", "query":{"Text":"SELECT 1"}});
        for option in [None, Some(false), Some(true)] {
            let mut value = omitted.clone();
            if let Some(option) = option {
                value["analyze_access"] = option.into();
            }
            let args: ::sql_fun_server_api::payloads::AnalyzeQueryArgs =
                ::serde_json::from_value(value).unwrap();
            let calls = std::cell::Cell::new(0);
            let result = collect_requested_accesses(*args.analyze_access(), || {
                calls.set(calls.get() + 1);
                Ok(::sql_fun_sqlast::sem::QueryAccess::default())
            });
            assert_eq!(result.is_some(), option == Some(true));
            assert_eq!(calls.get(), usize::from(option == Some(true)));
        }
    }
}

#[cfg(test)]
mod test_project_lints {
    use crate::{
        schema_cache::SchemaProject,
        session::query_analysis::{
            Bindings, QueryResult, QuerySource, SourceMap, StatementAnalysis,
        },
        test_helpers::create_cache_context,
    };
    use ::sql_fun_sqlast::{ast::Dialect, parse_statements, sem::SemAst};

    #[tokio::test]
    async fn explicit_project_lint_delivers_warning_and_keeps_query_complete() {
        let project = SchemaProject::new();
        let service = project.service();
        let schema = project.initialized_schema(&service).await;
        let sql = "SELECT value FROM retained";
        let source = QuerySource {
            text: sql.to_owned(),
            path: "query.sql".into(),
        };
        let mut mapping = SourceMap::default();
        mapping.push(sql, sql, None);
        let statement = parse_statements(sql, Dialect::postgres())
            .next()
            .unwrap()
            .unwrap();
        let bindings = Bindings {
            names: Vec::new(),
            hints: Vec::new(),
        };
        let analysis = StatementAnalysis::new(&statement, &bindings, &source, &schema, &mapping);
        let mut context = project.analysis_context_over(schema.base_context(), "products");
        let file = ::tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            r#"[[lint.deprecated]]
kind = "table"
name = ["retained"]
column = "value"
expect = true
"#,
        )
        .unwrap();
        let configuration = ::sql_fun_core::LintConfigurations::load_from(file.path()).unwrap();
        context.set_lint_configuration(&configuration);
        let pair = SemAst::from_ast(&statement, context, &mut create_cache_context()).unwrap();
        let mut result = QueryResult::for_statement(&statement, &mapping);
        result.sql = Some(sql.to_owned());
        analysis.complete(&mut result, pair, None, false, &configuration);
        assert!(result.complete);
        assert_eq!(result.columns.len(), 1);
        assert_eq!(result.problems.len(), 1);
        assert_eq!(result.problems[0].code(), "deprecated");
        assert!(result.lint_observations.entries()[0].occurred());
        assert!(result.lint_observations.entries()[0].expected());
    }
}
