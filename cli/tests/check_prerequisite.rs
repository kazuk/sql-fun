//! Command-specific prerequisite diagnostics without changing the parent PATH.

mod test_helpers;
#[cfg(unix)]
#[path = "check_prerequisite/unix.rs"]
mod unix;

use std::process::Command;

#[test]
fn check_reports_missing_expand_before_reading_project_metadata() {
    let isolated = ::tempfile::tempdir().unwrap();
    let output = Command::new(test_helpers::cli_executable())
        .current_dir(isolated.path())
        .env("PATH", isolated.path())
        .arg("check")
        .output()
        .unwrap();

    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("sql-fun check requires cargo-expand on PATH"),
        "{error}"
    );
    assert!(
        error.contains("cargo install --locked cargo-expand"),
        "{error}"
    );
    assert!(!error.contains("panicked"), "{error}");
}

#[test]
fn help_does_not_require_expand() {
    let isolated = ::tempfile::tempdir().unwrap();
    for args in [vec!["--help"], vec!["check", "--help"]] {
        let output = Command::new(test_helpers::cli_executable())
            .current_dir(isolated.path())
            .env("PATH", isolated.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
    }
}
