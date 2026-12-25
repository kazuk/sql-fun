#[cfg(unix)]
#[allow(dead_code)]
#[path = "test_helpers/check.rs"]
mod check;
// Shared integration suites compile only the fixture operations they use.
#[allow(dead_code)]
// Also loaded as api_helpers::executable via #[path], so resolve from this file.
#[path = "test_helpers/initialization.rs"]
mod initialization;
#[cfg(unix)]
#[allow(dead_code)]
#[path = "test_helpers/prerequisites.rs"]
mod prerequisites;
#[allow(dead_code)]
#[path = "../../sql-fun-client/tests/test_helpers/response_peer.rs"]
mod response_peer;

#[cfg(unix)]
#[allow(unused_imports)]
pub(crate) use self::check::expanded_named_query;
#[cfg(unix)]
#[allow(unused_imports)]
pub(crate) use self::prerequisites::empty_query_tools;
#[cfg(unix)]
#[allow(unused_imports)]
pub(crate) use self::prerequisites::expand_tools;
#[allow(unused_imports)]
pub(crate) use self::{
    initialization::{InitializedProject, reject_curl_download, retain_theme},
    response_peer::{ResponsePeer, analysis_result},
};

/// Nextest remaps the package binary when executing a relocated build archive.
/// Direct local invocations retain the contributor-provided executable input.
pub(crate) fn cli_executable() -> std::ffi::OsString {
    if let Some(binary) = std::env::var_os("NEXTEST_BIN_EXE_sql_fun") {
        return binary;
    }
    std::env::var_os("SQL_FUN_BIN").expect("nextest CLI binary or SQL_FUN_BIN must be set")
}
