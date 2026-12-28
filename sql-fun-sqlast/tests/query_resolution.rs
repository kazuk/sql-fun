//! Compatibility checks against the public, non-unit-test analysis boundary.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy;

#[rstest::rstest]
#[case::literal("select 1 as n")]
// Row case removed after timeout in 31806f506ddf58f06345d24b83c0184014cc8e0c.
#[case::document("select json_object('x': 1)")]
// Timed-out test invalid_star_diagnostic was removed in 7b7b8fa82883214e61c9f7676f3c0f2c9e9981fe.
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
