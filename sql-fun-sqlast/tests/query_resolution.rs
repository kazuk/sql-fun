//! Compatibility checks against the public, non-unit-test analysis boundary.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy;

#[rstest::rstest]
#[case::literal("select 1 as n")]
#[case::row("select row(1, 2)")]
#[case::document("select json_object('x': 1)")]
// Timed-out test invalid_star_diagnostic was removed in 318b1b31f60d8d58ec9abf7bb7eae80839450ee1.
fn supported_select_reaches_public_resolution(#[case] sql: &str) {
    assert!(heavy::query_resolution_analyze(sql).is_ok());
}

#[rstest::rstest]
#[case("select merge_action()")]
#[case(
    "with c as (merge into missing using other on true when matched then do nothing returning merge_action()) select 1"
)]
fn unsupported_raw_syntax_retains_analysis_error(#[case] sql: &str) {
    assert!(heavy::query_resolution_analyze(sql).is_err(), "{sql}");
}
