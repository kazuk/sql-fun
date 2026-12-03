//! SELECT predicate analysis preserves SQLite truthiness across the public API.

#![cfg(feature = "sqlite")]

#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy::qualified_columns::analyze_sqlite;

#[rstest::rstest]
#[case::where_integer("SELECT 1 WHERE 1", true)]
#[case::having_integer("SELECT 1 GROUP BY 1 HAVING 1", true)]
#[case::join_integer("SELECT 1 FROM (SELECT 1) a JOIN (SELECT 2) b ON 1", true)]
#[case::where_text("SELECT 1 WHERE 'true'", false)]
fn sqlite_accepts_truthy_operands(
    #[case] sql: &str,
    #[case] returns_row: bool,
) -> testresult::TestResult {
    let oracle = ::rusqlite::Connection::open_in_memory()?;
    assert_eq!(oracle.prepare(sql)?.exists([])?, returns_row);
    let analyzed = analyze_sqlite(sql)?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    assert!(query.result_columns().get_column_at(0).is_some());
    Ok(())
}
