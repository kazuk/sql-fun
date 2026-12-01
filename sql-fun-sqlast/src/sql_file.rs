use crate::{
    StringSpan, lint_postgres_identifier_assignments, parse_statements::split_postgres_statements,
};
use std::path::{Path, PathBuf};

/// Immutable SQL file snapshot with the hash of its original UTF-8 contents.
/// Reading and hashing happen once; subsequent analysis never reopens the file.
#[derive(Debug)]
pub struct SqlFileSnapshot {
    path: PathBuf,
    text: String,
    hash: String,
}

/// A lint finding with source presentation tied to one dump read.
pub struct SnapshotIdentifierWarning {
    problem: ::sql_fun_core::analysis_problem::AnalysisProblem,
    presentation: ::sql_fun_core::DiagnosticPresentation,
}

impl SnapshotIdentifierWarning {
    /// Structured warning with a statement-relative span.
    #[must_use]
    pub const fn problem(&self) -> &::sql_fun_core::analysis_problem::AnalysisProblem {
        &self.problem
    }

    /// Diagnostic presentation mapped to the original dump text.
    #[must_use]
    pub const fn presentation(&self) -> &::sql_fun_core::DiagnosticPresentation {
        &self.presentation
    }
}

impl SqlFileSnapshot {
    /// Read the explicitly supplied file and hash exactly the bytes read.
    ///
    /// # Errors
    /// Returns file access or UTF-8 decoding errors.
    pub fn read(path: &Path) -> Result<Self, std::io::Error> {
        Ok(Self::from_text(path, std::fs::read_to_string(path)?))
    }

    /// Build a snapshot from prepared SQL while retaining its source path.
    #[must_use]
    pub fn from_text(path: &Path, text: String) -> Self {
        let mut hasher = ::sql_fun_core::Hasher::new();
        hasher.append_str(&text);
        Self {
            path: path.to_path_buf(),
            text,
            hash: hasher.finish(),
        }
    }

    /// Original-content hash, before dialect preprocessing.
    #[must_use]
    pub fn content_hash(&self) -> &str {
        &self.hash
    }

    /// Source path retained for analysis diagnostics and cache identity.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Inspect PostgreSQL declarations in this exact dump for a project lint.
    /// Each warning carries presentation data mapped to the original dump.
    #[must_use]
    pub fn lint_postgres_identifiers(&self, limit: u64) -> Vec<SnapshotIdentifierWarning> {
        let source = self.postgres_text();
        let Ok(statements) = split_postgres_statements(&source) else {
            return Vec::new();
        };
        let mut findings = Vec::new();
        for statement in statements {
            let span = StringSpan::from_str_in_str(&source, statement);
            let original = span.get_from(&self.text).expect("snapshot offset");
            for problem in lint_postgres_identifier_assignments(statement, limit) {
                let presentation = ::sql_fun_core::DiagnosticPresentation::new(
                    &problem,
                    original,
                    ::sql_fun_core::SqlDialect::PostgreSQL,
                    span.offset(),
                );
                findings.push(SnapshotIdentifierWarning {
                    problem,
                    presentation,
                });
            }
        }
        findings
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }
    pub(crate) fn postgres_text(&self) -> String {
        comment_psql_commands(self.text.clone())
    }
}

fn comment_psql_commands(mut text: String) -> String {
    // Preserve UTF-8 validity and all original byte offsets.
    let mut offset = 0;
    let replacements: Vec<_> = text
        .split_inclusive('\n')
        .filter_map(|line| {
            let trimmed = line.trim_start();
            let start = offset + line.len() - trimmed.len();
            offset += line.len();
            if trimmed.starts_with('\\') {
                Some(start)
            } else {
                None
            }
        })
        .collect();
    for start in replacements {
        // A short command must not consume the newline or a multibyte character.
        let end = text[start..]
            .chars()
            .take(3)
            .take_while(|c| c.is_ascii() && *c != '\n' && *c != '\r')
            .count();
        if end >= 2 {
            let replacement = if end == 2 { "--" } else { "-- " };
            text.replace_range(start..start + end, replacement);
        } else {
            let line_end = text[start..]
                .find(['\r', '\n'])
                .map_or(text.len(), |len| start + len);
            let length = line_end - start;
            let replacement = if length >= 2 {
                format!("--{}", " ".repeat(length - 2))
            } else {
                " ".to_owned()
            };
            text.replace_range(start..line_end, &replacement);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use crate::sql_file::comment_psql_commands;

    #[rstest::rstest]
    #[case::normal("\\restrict abc\nSELECT 1;\n", "-- strict abc\nSELECT 1;\n")]
    #[case::indented("  \\x\r\nSELECT 1;", "  --\r\nSELECT 1;")]
    #[case::short("\\", " ")]
    #[case::unicode("\\é\n", "-- \n")]
    fn preserves_command_offsets(#[case] input: &str, #[case] expected: &str) {
        let actual = comment_psql_commands(input.to_owned());
        assert_eq!(actual, expected);
        assert_eq!(actual.len(), input.len());
    }
}
