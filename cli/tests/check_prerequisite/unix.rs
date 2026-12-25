use crate::{
    test_helpers,
    test_helpers::{cli_executable, expanded_named_query},
};

use std::process::Command;

#[test]
fn missing_default_reaches_query_extraction_for_named_datasource() {
    let project = expanded_named_query();
    let output = Command::new(cli_executable())
        .env_clear()
        .env("PATH", project.path())
        .env("SQL_FUN_HOME", project.path())
        .env("SQL_FUN_METADATA_FILE", project.path().join("Cargo.toml"))
        .current_dir(project.path())
        .args(["check", "--package", "fixture"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("cannot load lockfile for datasource configured"),
        "{error}"
    );
    assert!(!error.contains("no SQL queries found"), "{error}");
}

#[tokio::test]
async fn check_propagates_receive_limit_environment() -> ::testresult::TestResult {
    use crate::test_helpers::{ResponsePeer, analysis_result};
    let project = expanded_named_query();
    let peer = ResponsePeer::new(&analysis_result(1024)).await?;
    let output = ::tokio::process::Command::new(cli_executable())
        .env_clear()
        .env("PATH", project.path())
        .env("SQL_FUN_HOME", project.path())
        .env("SQL_FUN_METADATA_FILE", project.path().join("Cargo.toml"))
        .env("USER", peer.user())
        .env("SQL_FUN_SERVER", ResponsePeer::executable())
        .env("SQL_FUN_MAX_RESPONSE_BYTES", "64")
        .current_dir(project.path())
        .args(["check", "--force-rebuild", "--package", "fixture"])
        .output()
        .await?;
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(
        stderr.contains("response receive-size limit exceeded"),
        "{stderr}"
    );
    assert!(stderr.contains("limit 64 bytes"), "{stderr}");
    Ok(())
}

#[test]
fn non_executable_expand_is_reported_as_missing() {
    let tools = test_helpers::expand_tools(false);
    let output = Command::new(cli_executable())
        .current_dir(tools.path())
        .env("PATH", tools.path())
        .args(["check", "--package", "fixture"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("requires cargo-expand on PATH"), "{error}");
}

#[test]
fn expansion_failure_is_not_reported_as_a_missing_prerequisite() {
    let tools = test_helpers::expand_tools(true);
    let output = Command::new(cli_executable())
        .current_dir(tools.path())
        .env("PATH", tools.path())
        .args(["check", "--package", "fixture"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("cargo-expand exited non-success"), "{error}");
    assert!(!error.contains("requires cargo-expand on PATH"), "{error}");
}

#[rstest::rstest]
#[case::ordinary(&[])]
#[case::validate_only(&["--validate-only"])]
#[case::force(&["--force-rebuild"])]
fn empty_extraction_warns_without_opening_lockfiles(#[case] options: &[&str]) {
    let tools = test_helpers::empty_query_tools();
    let sentinel = tools.path().join("selected.develop.lock");
    let before = std::fs::read(&sentinel).unwrap();
    let output = Command::new(cli_executable())
        .current_dir(tools.path())
        .env("PATH", tools.path())
        .env("SQL_FUN_CHECK_PROGRESS", "silent")
        .env("SQL_FUN_SERVER", "/nonexistent/server")
        .args(["--datasource", "selected", "check", "--package", "fixture"])
        .args(options)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("warning: no SQL queries found in the selected targets")
    );
    assert_eq!(std::fs::read(&sentinel).unwrap(), before);
}

#[rstest::rstest]
#[case::default(None, None, true)]
#[case::silent_env(Some("silent"), None, false)]
#[case::names_env(Some("names"), None, true)]
#[case::dots_env(Some("dots"), None, true)]
#[case::cli_wins(Some("names"), Some("silent"), false)]
#[case::cli_names(Some("silent"), Some("names"), true)]
fn progress_configuration_uses_cli_over_environment(
    #[case] env: Option<&str>,
    #[case] cli: Option<&str>,
    #[case] visible: bool,
) {
    let tools = test_helpers::expand_tools(true);
    let mut command = Command::new(cli_executable());
    command
        .current_dir(tools.path())
        .env("PATH", tools.path())
        .env_remove("SQL_FUN_CHECK_PROGRESS")
        .args(["check", "--package", "fixture"]);
    if let Some(value) = env {
        command.env("SQL_FUN_CHECK_PROGRESS", value);
    }
    if let Some(value) = cli {
        command.args(["--progress", value]);
    }
    let output = command.output().unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.contains("Extracting"), visible);
    assert_eq!(stdout.contains("Stopped"), visible);
    assert!(!stdout.contains("Completed"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cargo-expand exited non-success"));
}

#[test]
fn invalid_progress_is_an_argument_error() {
    let output = Command::new(cli_executable())
        .env("SQL_FUN_CHECK_PROGRESS", "unknown")
        .arg("check")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid value"));
}
