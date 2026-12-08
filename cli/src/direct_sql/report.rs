use crate::direct_sql::{expectation::Difference, results::AnalysisReport};
use std::{io::Write, path::Path, time::Duration};

use ::quick_xml::{
    Writer,
    events::{BytesEnd, BytesStart, BytesText, Event},
};

enum Failure {
    AnalysisDiagnostics,
    Differences(Vec<Difference>),
    Message(String),
}

impl Failure {
    fn messages(&self, color: bool) -> Vec<String> {
        match self {
            Self::AnalysisDiagnostics => Vec::new(),
            Self::Differences(differences) => differences
                .iter()
                .map(|difference| difference.format(color))
                .collect(),
            Self::Message(message) => vec![message.clone()],
        }
    }
}

enum Outcome {
    Pass,
    Fail(Failure),
    Error(ExecutionError),
    Skip(String),
}

struct ExecutionError {
    message: String,
    previous_failure: Option<Failure>,
}

impl Outcome {
    const fn console_label(&self) -> &str {
        match self {
            Self::Pass => "PASS",
            Self::Fail(_) => "FAIL",
            Self::Error(_) => "ERROR",
            Self::Skip(_) => "SKIP",
        }
    }

    const fn junit_tag(&self) -> Option<&str> {
        match self {
            Self::Pass => None,
            Self::Fail(_) => Some("failure"),
            Self::Error(_) => Some("error"),
            Self::Skip(_) => Some("skipped"),
        }
    }

    fn messages(&self, color: bool) -> Vec<String> {
        match self {
            Self::Pass => Vec::new(),
            Self::Fail(failure) => failure.messages(color),
            Self::Error(error) => {
                let mut messages = vec![error.message.clone()];
                if let Some(failure) = &error.previous_failure {
                    messages.extend(failure.messages(color));
                }
                messages
            }
            Self::Skip(reason) => vec![reason.clone()],
        }
    }
}

pub(super) struct Case {
    name: String,
    duration: Duration,
    outcome: Outcome,
    diagnostic_context: Vec<String>,
    analysis: Option<AnalysisReport>,
}
impl Case {
    pub(super) fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            duration: Duration::ZERO,
            outcome: Outcome::Pass,
            diagnostic_context: Vec::new(),
            analysis: None,
        }
    }
    pub(super) fn enable_analysis(&mut self) {
        self.analysis = Some(AnalysisReport::default());
    }
    pub(super) const fn analysis_mut(&mut self) -> Option<&mut AnalysisReport> {
        self.analysis.as_mut()
    }
    pub(super) fn print_analysis(&self, color: bool) -> std::io::Result<()> {
        if let Some(report) = &self.analysis {
            report.write(
                &mut std::io::stdout().lock(),
                &mut std::io::stderr().lock(),
                &self.name,
                match &self.outcome {
                    Outcome::Error(error) => Some(error.message.as_str()),
                    _ => None,
                },
                color,
            )?;
        }
        Ok(())
    }
    pub(super) const fn set_duration(&mut self, duration: Duration) {
        self.duration = duration;
    }
    pub(super) fn set_failures(&mut self, failures: Vec<Difference>) {
        self.outcome = if !failures.is_empty() {
            Outcome::Fail(Failure::Differences(failures))
        } else if self
            .analysis
            .as_ref()
            .is_some_and(|report| !report.passed())
        {
            Outcome::Fail(Failure::AnalysisDiagnostics)
        } else {
            Outcome::Pass
        };
    }
    pub(super) fn set_diagnostic_context(&mut self, context: Vec<String>) {
        self.diagnostic_context = context;
    }
    pub(super) fn append_error(&mut self, error: &str) {
        if let Outcome::Error(existing) = &mut self.outcome {
            existing.message.push('\n');
            existing.message.push_str(error);
            return;
        }
        let previous_failure = match std::mem::replace(&mut self.outcome, Outcome::Pass) {
            Outcome::Fail(failure) => Some(failure),
            _ => None,
        };
        self.outcome = Outcome::Error(ExecutionError {
            message: error.to_owned(),
            previous_failure,
        });
    }
    pub(super) const fn has_error(&self) -> bool {
        matches!(self.outcome, Outcome::Error(_))
    }
    pub(super) fn set_failure_message(&mut self, message: String) {
        self.outcome = Outcome::Fail(Failure::Message(message));
    }
    pub(super) fn skip(&mut self, blockers: &[&str]) {
        self.outcome = Outcome::Skip(format!("Blocked by preconditions: {}", blockers.join(", ")));
    }
    pub(super) const fn skipped(&self) -> bool {
        matches!(self.outcome, Outcome::Skip(_))
    }
    const fn failed(&self) -> bool {
        matches!(self.outcome, Outcome::Fail(_))
    }
    pub(super) const fn passed(&self) -> bool {
        matches!(self.outcome, Outcome::Pass)
    }
    pub(super) fn print(&self, color: bool) -> std::io::Result<()> {
        self.write_console(&mut std::io::stdout().lock(), color)
    }
    fn write_console(&self, output: &mut impl Write, color: bool) -> std::io::Result<()> {
        writeln!(output, "{} {}", self.outcome.console_label(), self.name)?;
        for message in self
            .outcome
            .messages(color)
            .iter()
            .chain(&self.diagnostic_context)
        {
            for line in message.lines() {
                writeln!(output, "  {line}")?;
            }
        }
        if !self.passed() {
            writeln!(output)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_console {
    use crate::direct_sql::{expectation::Difference, report::Case};

    #[test]
    fn indents_each_detail_line_and_separates_failure_cases() -> ::testresult::TestResult {
        let mut failed = Case::new("query[0]");
        failed.set_failures(vec![Difference::column_field(0, "name", "id", "other")]);
        let mut error = Case::new("query[1]");
        error.set_failures(vec![Difference::column_field(0, "name", "id", "other")]);
        error.append_error("transport failure\nconnection closed");
        let mut output = Vec::new();
        failed.write_console(&mut output, false)?;
        error.write_console(&mut output, false)?;
        Case::new("query[2]").write_console(&mut output, false)?;
        assert_eq!(
            String::from_utf8(output)?,
            concat!(
                "FAIL query[0]\n  Column 0 · name\n    Expected: id\n    Actual:   other\n\n",
                "ERROR query[1]\n  transport failure\n  connection closed\n",
                "  Column 0 · name\n    Expected: id\n    Actual:   other\n\n",
                "PASS query[2]\n",
            )
        );
        Ok(())
    }
}

/// Replace XML 1.0-disallowed characters in report text without dropping the case.
fn xml_text(value: &str) -> String {
    value.chars().map(|character| if matches!(character, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}') { character } else { '\u{fffd}' }).collect()
}

pub(super) struct SuiteIssue {
    datasource: String,
    duration: Duration,
    details: String,
    execution_error: bool,
}

impl SuiteIssue {
    pub(super) fn from_report(
        datasource: &str,
        duration: Duration,
        report: Result<Vec<String>, ::anyhow::Error>,
    ) -> Option<Self> {
        let (details, execution_error) = match report {
            Ok(messages) if messages.is_empty() => return None,
            Ok(messages) => (messages.join("\n"), false),
            Err(error) => (format!("cannot report lint expectations: {error:#}"), true),
        };
        Some(Self {
            datasource: datasource.to_owned(),
            duration,
            details,
            execution_error,
        })
    }

    pub(super) const fn has_error(&self) -> bool {
        self.execution_error
    }

    pub(super) fn print(&self) -> std::io::Result<()> {
        let mut output = std::io::stdout().lock();
        let status = if self.execution_error {
            "ERROR"
        } else {
            "FAIL"
        };
        writeln!(
            output,
            "{status} lint expectations (datasource {})",
            self.datasource
        )?;
        for line in self.details.lines() {
            writeln!(output, "  {line}")?;
        }
        if self.execution_error {
            writeln!(output, "1 suite result: 0 failed, 1 errored")
        } else {
            writeln!(output, "1 suite result: 1 failed, 0 errored")
        }
    }

    fn write_junit(&self, writer: &mut Writer<Vec<u8>>) -> Result<(), ::anyhow::Error> {
        start_suite(
            writer,
            "sql-fun test lint expectations",
            1,
            usize::from(!self.execution_error),
            usize::from(self.execution_error),
            self.duration,
            0,
        )?;
        let kind = if self.execution_error {
            "error"
        } else {
            "failure"
        };
        write_testcase(
            writer,
            &format!("lint expectations (datasource {})", self.datasource),
            self.duration,
            Some((kind, &self.details)),
        )?;
        writer.write_event(Event::End(BytesEnd::new("testsuite")))?;
        Ok(())
    }
}

pub(super) fn write_report(
    path: &Path,
    cases: &[Case],
    lint_issue: Option<&SuiteIssue>,
    preconditions: &std::collections::BTreeMap<String, Case>,
    snapshots: &[Case],
) -> Result<(), ::anyhow::Error> {
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    writer.write_event(Event::Start(BytesStart::new("testsuites")))?;
    write_case_suite(&mut writer, "sql-fun test", cases.iter())?;
    if !preconditions.is_empty() {
        write_case_suite(
            &mut writer,
            "sql-fun test preconditions",
            preconditions.values(),
        )?;
    }
    if !snapshots.is_empty() {
        write_case_suite(
            &mut writer,
            "sql-fun test schema snapshots",
            snapshots.iter(),
        )?;
    }
    if let Some(issue) = lint_issue {
        issue.write_junit(&mut writer)?;
    }
    writer.write_event(Event::End(BytesEnd::new("testsuites")))?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, writer.into_inner())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::direct_sql::{
        expectation::Difference,
        report::{Case, write_report},
    };
    #[test]
    fn report_is_parseable_with_pass_failure_error_and_special_text() -> ::testresult::TestResult {
        let directory = ::tempfile::tempdir()?;
        let path = directory.path().join("nested/junit.xml");
        let mut failed = Case::new("source<&\"[1]");
        failed.set_failures(vec![Difference::column_field(
            0, "name", "<id> &", "名前\0",
        )]);
        let mut error = Case::new("source[2]");
        error.append_error("transport failure");
        write_report(
            &path,
            &[Case::new("source[0]"), failed, error],
            None,
            &std::collections::BTreeMap::new(),
            &[],
        )?;
        let text = std::fs::read_to_string(path)?;
        assert!(!text.contains('\0'));
        assert!(text.contains('\u{fffd}'));
        let mut reader = ::quick_xml::Reader::from_str(&text);
        let mut cases = 0;
        let mut failures = 0;
        let mut errors = 0;
        loop {
            match reader.read_event()? {
                ::quick_xml::events::Event::Start(element) => match element.name().as_ref() {
                    "testcase" => {
                        cases += 1;
                        for attribute in element.attributes() {
                            let attribute = attribute?;
                            attribute.normalized_value(::quick_xml::XmlVersion::Implicit1_0)?;
                        }
                    }
                    "failure" => failures += 1,
                    "error" => errors += 1,
                    _ => {}
                },
                ::quick_xml::events::Event::Eof => break,
                _ => {}
            }
        }
        assert_eq!((cases, failures, errors), (3, 1, 1));
        Ok(())
    }
}

fn write_case_suite<'a>(
    writer: &mut Writer<Vec<u8>>,
    name: &str,
    cases: impl ExactSizeIterator<Item = &'a Case> + Clone,
) -> Result<(), ::anyhow::Error> {
    let failures = cases.clone().filter(|case| case.failed()).count();
    let errors = cases.clone().filter(|case| case.has_error()).count();
    let skipped = cases.clone().filter(|case| case.skipped()).count();
    let duration = cases.clone().map(|case| case.duration).sum();
    start_suite(
        writer,
        name,
        cases.len(),
        failures,
        errors,
        duration,
        skipped,
    )?;
    for case in cases {
        let problem = case
            .outcome
            .junit_tag()
            .map(|tag| (tag, case.outcome.messages(false).join("\n")));
        write_testcase(
            writer,
            &case.name,
            case.duration,
            problem
                .as_ref()
                .map(|(kind, message)| (*kind, message.as_str())),
        )?;
    }
    writer.write_event(Event::End(BytesEnd::new("testsuite")))?;
    Ok(())
}

fn start_suite(
    writer: &mut Writer<Vec<u8>>,
    name: &str,
    tests: usize,
    failures: usize,
    errors: usize,
    duration: Duration,
    skipped: usize,
) -> Result<(), ::anyhow::Error> {
    let tests = tests.to_string();
    let failures = failures.to_string();
    let errors = errors.to_string();
    let duration = duration.as_secs_f64().to_string();
    let mut suite = BytesStart::new("testsuite");
    suite.push_attribute(("name", name));
    suite.push_attribute(("tests", tests.as_str()));
    suite.push_attribute(("failures", failures.as_str()));
    suite.push_attribute(("errors", errors.as_str()));
    let skipped = skipped.to_string();
    if skipped != "0" {
        suite.push_attribute(("skipped", skipped.as_str()));
    }
    suite.push_attribute(("time", duration.as_str()));
    writer.write_event(Event::Start(suite))?;
    Ok(())
}

fn write_testcase(
    writer: &mut Writer<Vec<u8>>,
    name: &str,
    duration: Duration,
    problem: Option<(&str, &str)>,
) -> Result<(), ::anyhow::Error> {
    let name = xml_text(name);
    let time = duration.as_secs_f64().to_string();
    let mut element = BytesStart::new("testcase");
    element.push_attribute(("classname", "sql-fun"));
    // Attribute tuples are escaped by quick-xml, as is text via BytesText::new.
    element.push_attribute(("name", name.as_str()));
    element.push_attribute(("time", time.as_str()));
    writer.write_event(Event::Start(element))?;
    if let Some((kind, message)) = problem {
        writer.write_event(Event::Start(BytesStart::new(kind)))?;
        writer.write_event(Event::Text(BytesText::new(&xml_text(message))))?;
        writer.write_event(Event::End(BytesEnd::new(kind)))?;
    }
    writer.write_event(Event::End(BytesEnd::new("testcase")))?;
    Ok(())
}
