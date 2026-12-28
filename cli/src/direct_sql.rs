mod expectation;
mod input;
mod preconditions;
mod report;
mod results;
mod schema_snapshots;
mod snapshot_difference;
mod test_input;

use crate::{DiagnosticRenderer, api::ApiArgs};

use self::{
    expectation::Expectation,
    input::SqlInputs,
    report::{Case, SuiteIssue},
    test_input::TestInputs,
};
use crate::{
    analysis::{
        PreparedDiagnostics, initialization, prepare_diagnostics, prepare_tokens, request_typed,
    },
    diagnostic::terminal_color,
};
use std::{collections::BTreeMap, io::IsTerminal, path::PathBuf, process::ExitCode, time::Instant};

use ::anyhow::Context;
use ::sql_fun_client::{
    TcpJsonRpcClientAsync,
    payloads::{
        AnalyzeQueryArgs, AnalyzeQueryResponse, ContextHandle, ReportLintExpectationsArgs,
        ReportLintExpectationsResponse, SchemaContext,
    },
};
use ::sql_fun_core::{SchemaLevel, SqlFunArgs};

/// Analyze inline SQL or an explicit SQL file or structured selection.
#[derive(Debug, Clone, clap::Args)]
pub struct AnalyzeArgs {
    /// Literal SQL to analyze.
    #[arg(required_unless_present = "sql_file", conflicts_with = "sql_file")]
    sql: Option<String>,
    /// SQL filename, optionally followed by `#JSONPath`.
    #[arg(long, value_name = "FILE[#JSONPath]", required_unless_present = "sql")]
    sql_file: Option<String>,
    /// Cumulative schema prefix to load. Excluded SQL files are never accessed.
    #[arg(long, value_enum, default_value = "project")]
    schema_level: SchemaLevel,
    /// Disable relation/column access analysis and its output.
    #[arg(long)]
    no_column_access: bool,
    /// Additionally write SQL diagnostics to stderr.
    #[arg(long)]
    diagnostics_to_stderr: bool,
}
/// Check diagnostic sets and result-column contracts for explicit SQL inputs.
#[derive(Debug, Clone, clap::Args)]
pub struct TestArgs {
    #[command(flatten)]
    input: InputArgs,
    /// Legacy SQL expectations, optionally followed by `#JSONPath`.
    /// Without this option, INPUT is a JSON/TOML/YAML named case array or suite,
    /// optionally followed by `#JSONPath`.
    #[arg(long)]
    expect: Option<String>,
    /// Continue after schema diagnostics up to this severity; diagnostics are still displayed.
    #[arg(long, value_enum)]
    ignore_schema_diagnostics: Option<SchemaDiagnosticThreshold>,
    /// Write SQL testcase results and any suite-level lint failure or error to this `JUnit` file.
    #[arg(long)]
    junit_xml: Option<PathBuf>,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum SchemaDiagnosticThreshold {
    Warning,
    Error,
}

#[derive(Debug, Clone, clap::Args)]
struct InputArgs {
    /// Input filename or structured selection (`filename#JSONPath`).
    input: String,
    /// Cumulative schema prefix to load. Excluded SQL files are never accessed.
    #[arg(long, value_enum, default_value = "project")]
    schema_level: SchemaLevel,
}
impl AnalyzeArgs {
    pub(crate) async fn execute(&self, args: &SqlFunArgs) -> Result<ExitCode, ::anyhow::Error> {
        let inputs = if let Some(sql) = &self.sql {
            SqlInputs::inline(sql)
        } else if let Some(file) = &self.sql_file {
            SqlInputs::load(file)?
        } else {
            ::anyhow::bail!("SQL input is required")
        };
        let report = execute(
            args,
            self.schema_level,
            &inputs,
            None,
            !self.no_column_access,
            self.diagnostics_to_stderr,
            None,
        )
        .await;
        finish(
            &report,
            None,
            false,
            terminal_color(args.term_color(), std::io::stdout().is_terminal()),
        )
    }
}
impl TestArgs {
    pub(crate) async fn execute(&self, args: &SqlFunArgs) -> Result<ExitCode, ::anyhow::Error> {
        let inputs = TestInputs::load(&self.input.input, self.expect.as_deref())?;
        let report = execute(
            args,
            self.input.schema_level,
            inputs.sql(),
            Some(&inputs),
            false,
            false,
            self.ignore_schema_diagnostics,
        )
        .await;
        finish(
            &report,
            self.junit_xml.as_deref(),
            true,
            terminal_color(args.term_color(), std::io::stdout().is_terminal()),
        )
    }
}
struct RunReport {
    cases: Vec<Case>,
    lint_issue: Option<SuiteIssue>,
    preconditions: BTreeMap<String, Case>,
    snapshots: Vec<Case>,
}

impl RunReport {
    fn print(&self, testing: bool, color: bool) -> std::io::Result<()> {
        for case in self.preconditions.values().chain(&self.snapshots) {
            case.print(color)?;
        }
        for case in &self.cases {
            if testing {
                case.print(color)?;
            } else {
                case.print_analysis(color)?;
            }
        }
        if testing {
            use std::io::Write;
            let passed = self
                .cases
                .iter()
                .chain(&self.snapshots)
                .filter(|case| case.passed())
                .count();
            let skipped = self.cases.iter().filter(|case| case.skipped()).count();
            let total = self.cases.len() + self.snapshots.len();
            let failed = total - passed - skipped;
            let mut output = std::io::stdout().lock();
            write!(
                output,
                "{total} cases: {passed} passed, {failed} failed or errored"
            )?;
            if skipped != 0 {
                write!(output, ", {skipped} skipped")?;
            }
            writeln!(output)?;
        }
        if let Some(issue) = &self.lint_issue {
            issue.print()?;
        }
        Ok(())
    }

    fn exit_code(&self) -> ExitCode {
        if self.lint_issue.is_none()
            && self
                .cases
                .iter()
                .all(|case| case.passed() || case.skipped())
            && self.preconditions.values().all(Case::passed)
            && self.snapshots.iter().all(Case::passed)
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

fn finish(
    report: &RunReport,
    junit: Option<&std::path::Path>,
    testing: bool,
    color: bool,
) -> Result<ExitCode, ::anyhow::Error> {
    // Console errors must not prevent the requested report from being written.
    let console = report.print(testing, color);
    if let Some(path) = junit {
        report::write_report(
            path,
            &report.cases,
            report.lint_issue.as_ref(),
            &report.preconditions,
            &report.snapshots,
        )
        .with_context(|| format!("cannot write JUnit report {}", path.display()))?;
    }
    console?;
    Ok(report.exit_code())
}

async fn execute(
    args: &SqlFunArgs,
    level: SchemaLevel,
    inputs: &SqlInputs,
    test: Option<&TestInputs>,
    analyze_access: bool,
    diagnostics_to_stderr: bool,
    schema_threshold: Option<SchemaDiagnosticThreshold>,
) -> RunReport {
    let mut cases: Vec<_> = inputs
        .queries()
        .iter()
        .enumerate()
        .map(|(index, _)| Case::new(&inputs.identity(index)))
        .collect();
    if test.is_none() {
        for case in &mut cases {
            case.enable_analysis();
        }
    }
    let setup = async {
        let datasource = args.datasource().context(
            "analyze/test require an explicitly selected --datasource (or SQL_FUN_DATASOURCE)",
        )?;
        let request = initialization(args, datasource, level)
            .with_context(|| format!("cannot set up datasource {datasource:?}"))?;
        let renderer = DiagnosticRenderer::from_args(args)?;
        let stdout_renderer = Some(DiagnosticRenderer::for_terminal(
            args,
            std::io::stdout().is_terminal(),
        )?);
        let mut client = ApiArgs::from_environment()?.connect().await?;
        let initialized = initialize(&mut client, &request, &renderer, schema_threshold).await;
        let initialized = match initialized {
            Ok(context) => context,
            Err(error) => {
                let _ = client.finish().await;
                return Err(error);
            }
        };
        Ok::<_, ::anyhow::Error>((
            SchemaSession {
                client,
                context: initialized,
                datasource,
            },
            SessionRenderers {
                stderr: renderer,
                stdout: stdout_renderer,
                duplicate: diagnostics_to_stderr,
            },
        ))
    }
    .await;
    let (session, renderers) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            for case in &mut cases {
                case.append_error(&format!("schema setup: {error:#}"));
            }
            return RunReport {
                cases,
                lint_issue: None,
                preconditions: BTreeMap::new(),
                snapshots: test.map_or_else(Vec::new, |test| {
                    test.snapshots()
                        .iter()
                        .map(|snapshot| snapshot.setup_error(&error))
                        .collect()
                }),
            };
        }
    };
    execute_session(session, renderers, inputs, test, analyze_access, cases).await
}

struct SessionRenderers {
    stderr: DiagnosticRenderer,
    stdout: Option<DiagnosticRenderer>,
    duplicate: bool,
}

struct SchemaSession<'a> {
    client: TcpJsonRpcClientAsync,
    context: SchemaContext,
    datasource: &'a str,
}

async fn execute_session(
    session: SchemaSession<'_>,
    renderers: SessionRenderers,
    inputs: &SqlInputs,
    test: Option<&TestInputs>,
    analyze_access: bool,
    mut cases: Vec<Case>,
) -> RunReport {
    let SchemaSession {
        mut client,
        context,
        datasource,
    } = session;
    let handle = context
        .context_handle()
        .as_ref()
        .expect("validated schema context");
    let preconditions = check_preconditions(&mut client, handle, test, &mut cases).await;
    run_cases(
        &mut client,
        handle,
        &renderers,
        inputs,
        test.map(TestInputs::expectations),
        analyze_access,
        &mut cases,
    )
    .await;
    let mut snapshots = Vec::new();
    if let Some(test) = test {
        for snapshot in test.snapshots() {
            snapshots.push(snapshot.evaluate(&mut client, handle).await);
        }
    }
    let lint_issue = if test.is_some() {
        check_lint_expectations(&mut client, handle, datasource).await
    } else {
        None
    };
    if let Err(error) = client.finish().await {
        let report_error = test.is_none()
            || !cases
                .iter()
                .chain(preconditions.values())
                .chain(&snapshots)
                .any(Case::has_error);
        if report_error && !lint_issue.as_ref().is_some_and(SuiteIssue::has_error) {
            let last_case = if let Some(snapshot) = snapshots.last_mut() {
                Some(snapshot)
            } else {
                cases.iter_mut().rev().find(|case| !case.skipped())
            };
            if let Some(case) = last_case {
                case.append_error(&format!("analysis session completion: {error}"));
            }
        }
    }

    RunReport {
        cases,
        lint_issue,
        preconditions,
        snapshots,
    }
}

#[cfg(test)]
mod test_execute_session {
    use crate::{
        direct_sql::{
            Case, SchemaSession, SessionRenderers, SqlInputs, TestInputs, execute_session,
        },
        test_helpers,
    };
    #[tokio::test]
    async fn analyze_keeps_independent_outcomes_after_rpc_failure() -> ::testresult::TestResult {
        let fixture = test_helpers::SessionInputs::new(&["ok", "api_error", "ok"])?;
        let inputs = SqlInputs::load(&fixture.selection())?;
        let (client, peer) = test_helpers::session_peer().await;
        let cases = inputs
            .queries()
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let mut case = Case::new(&inputs.identity(index));
                case.enable_analysis();
                case
            })
            .collect();
        let report = execute_session(
            SchemaSession {
                client,
                context: test_helpers::context(),
                datasource: "products",
            },
            SessionRenderers {
                stderr: test_helpers::renderer()?,
                stdout: Some(test_helpers::renderer()?),
                duplicate: false,
            },
            &inputs,
            None,
            true,
            cases,
        )
        .await;
        peer.await?;
        let cases = report.cases;
        assert_eq!(cases.iter().filter(|case| case.passed()).count(), 2);
        assert!(cases[1].has_error());
        Ok(())
    }

    #[rstest::rstest]
    #[case::rpc_continues(vec!["ok", "api_error", "ok"], 2, 1)]
    #[case::terminal_marks_remaining(vec!["ok", "transport_error", "ok"], 1, 2)]
    #[tokio::test]
    async fn independent_cases_keep_their_outcomes_after_execution_errors(
        #[case] queries: Vec<&str>,
        #[case] passes: usize,
        #[case] errors: usize,
    ) -> ::testresult::TestResult {
        let fixture = test_helpers::SessionInputs::new(&queries)?;
        let test = TestInputs::load(&fixture.selection(), Some(&fixture.expectations()))?;
        let inputs = test.sql();
        let renderer = test_helpers::renderer()?;
        let (client, peer) = test_helpers::session_peer().await;
        let cases = inputs
            .queries()
            .iter()
            .enumerate()
            .map(|(index, _)| Case::new(&inputs.identity(index)))
            .collect();
        let report = execute_session(
            SchemaSession {
                client,
                context: test_helpers::context(),
                datasource: "products",
            },
            SessionRenderers {
                stderr: renderer,
                stdout: Some(test_helpers::renderer()?),
                duplicate: false,
            },
            inputs,
            Some(&test),
            false,
            cases,
        )
        .await;
        peer.await?;
        assert_eq!(report.lint_issue.is_some(), errors > 1);
        let cases = report.cases;
        assert_eq!(cases.iter().filter(|case| case.passed()).count(), passes);
        assert_eq!(cases.iter().filter(|case| case.has_error()).count(), errors);
        Ok(())
    }
}

async fn check_preconditions(
    client: &mut TcpJsonRpcClientAsync,
    handle: &ContextHandle,
    test: Option<&TestInputs>,
    cases: &mut [Case],
) -> BTreeMap<String, Case> {
    let Some(test) = test else {
        return BTreeMap::new();
    };
    let preconditions = test.preconditions().evaluate(client, handle).await;
    for (index, case) in cases.iter_mut().enumerate() {
        let blockers: Vec<_> = test
            .requirements(index)
            .iter()
            .map(String::as_str)
            .filter(|name| !preconditions[*name].passed())
            .collect();
        if !blockers.is_empty() {
            case.skip(&blockers);
        }
    }
    preconditions
}

async fn check_lint_expectations(
    client: &mut TcpJsonRpcClientAsync,
    handle: &ContextHandle,
    datasource: &str,
) -> Option<SuiteIssue> {
    let start = Instant::now();
    let request = ReportLintExpectationsArgs::new(handle);
    let result = async {
        let response: ReportLintExpectationsResponse =
            request_typed(client, "report_lint_expectations", &request).await?;
        let renderer = DiagnosticRenderer::plain();
        response
            .problems()
            .items()
            .iter()
            .map(|diagnostic| {
                let problem = diagnostic
                    .semantic_problem()
                    .as_ref()
                    .context("missing structured lint diagnostic")?;
                renderer.render_problem(problem, (*diagnostic.severity()).into(), None, None)
            })
            .collect::<Result<Vec<_>, ::anyhow::Error>>()
    }
    .await;
    SuiteIssue::from_report(datasource, start.elapsed(), result)
}

async fn run_cases(
    client: &mut TcpJsonRpcClientAsync,
    handle: &ContextHandle,
    renderers: &SessionRenderers,
    inputs: &SqlInputs,
    expectations: Option<&[Expectation]>,
    analyze_access: bool,
    cases: &mut [Case],
) {
    for (index, query) in inputs.queries().iter().enumerate() {
        if cases[index].skipped() {
            continue;
        }
        let start = Instant::now();
        let result = async {
            let request = AnalyzeQueryArgs::new(handle, query);
            let request = if analyze_access {
                request.with_access_analysis()
            } else {
                request
            };
            let response: AnalyzeQueryResponse =
                request_typed(client, "analyze_query", &request).await?;
            let prepared = prepare_tokens(client, &response).await;
            if let Some(expectations) = expectations {
                let output_renderer = renderers
                    .stdout
                    .as_ref()
                    .context("missing stdout renderer")?;
                compare_test_case(
                    &expectations[index],
                    &response,
                    &prepared,
                    output_renderer,
                    &mut cases[index],
                    index,
                )
            } else {
                let report = cases[index]
                    .analysis_mut()
                    .context("missing analysis report")?;
                let output_renderer = renderers
                    .stdout
                    .as_ref()
                    .context("missing stdout renderer")?;
                let duplicate_renderer = if renderers.duplicate {
                    Some(&renderers.stderr)
                } else {
                    None
                };
                report.collect(
                    &response,
                    &prepared,
                    output_renderer,
                    duplicate_renderer,
                    analyze_access,
                )?;
                Ok(Vec::new())
            }
        }
        .await;
        match result {
            Ok(failures) => cases[index].set_failures(failures),
            Err(error) => cases[index].append_error(&format!("{error:#}")),
        }
        cases[index].set_duration(start.elapsed());
    }
}

fn compare_test_case(
    expectation: &Expectation,
    response: &AnalyzeQueryResponse,
    prepared: &PreparedDiagnostics,
    renderer: &DiagnosticRenderer,
    case: &mut Case,
    case_index: usize,
) -> Result<Vec<expectation::Difference>, ::anyhow::Error> {
    let differences = expectation.differences(response)?;
    let mut diagnostic_context = Vec::new();
    for (statement, item) in response.queries().items().iter().enumerate() {
        for diagnostic in item.probrems().items() {
            // Rendering errors remain execution errors even on a passing case.
            let report_text = prepared.render(diagnostic, renderer)?;
            if differences
                .iter()
                .any(|difference| difference.includes_diagnostic(diagnostic.code()))
            {
                diagnostic_context.push(format!(
                    "Case {case_index}, statement {statement}\n{report_text}"
                ));
            }
        }
    }
    if let Some(error) = prepared.error() {
        ::anyhow::bail!("cannot tokenize SQL diagnostics: {error}");
    }
    case.set_diagnostic_context(diagnostic_context);
    Ok(differences)
}

async fn initialize(
    client: &mut TcpJsonRpcClientAsync,
    request: &::sql_fun_client::payloads::InitializeSchemaArgs,
    renderer: &DiagnosticRenderer,
    threshold: Option<SchemaDiagnosticThreshold>,
) -> Result<SchemaContext, ::anyhow::Error> {
    let context: SchemaContext =
        request_typed(client, "initialize_schema_context", request).await?;
    let prepared = prepare_diagnostics(client, context.problems().items()).await;
    for diagnostic in context.problems().items() {
        use std::io::Write;
        writeln!(
            std::io::stderr().lock(),
            "schema initialization\n{}",
            prepared.render(diagnostic, renderer)?
        )?;
    }
    if let Some(error) = prepared.error() {
        ::anyhow::bail!("cannot tokenize schema diagnostics: {error}");
    }
    ::anyhow::ensure!(
        matches!(threshold, Some(SchemaDiagnosticThreshold::Error))
            || !context
                .problems()
                .items()
                .iter()
                .any(|diagnostic| *diagnostic.severity()
                    == ::sql_fun_client::payloads::DiagnosticSeverity::error()),
        "schema initialization has error-level diagnostics"
    );
    ::anyhow::ensure!(
        context.context_handle().is_some(),
        "schema initialization returned no context handle"
    );
    Ok(context)
}
