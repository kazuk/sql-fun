//! Contracts between completed ALTER analysis, catalog updates and subsequent analysis.

use crate::{
    ast::Dialect,
    context::BaseParseContext,
    sem::{AlterTable, Kind, RowSecurityAction, RowSecurityOutcome},
    test_helpers,
};

#[rstest::rstest]
#[case::enable("ENABLE", RowSecurityAction::enable(), true, true)]
#[case::disable("DISABLE", RowSecurityAction::disable(), false, true)]
#[case::force("FORCE", RowSecurityAction::force(), true, true)]
#[case::no_force("NO FORCE", RowSecurityAction::no_force(), true, false)]
fn row_security_analysis_and_application(
    #[case] operation: &str,
    #[case] action: RowSecurityAction,
    #[case] enabled: bool,
    #[case] forced: bool,
) -> testresult::TestResult {
    let context = test_helpers::seed("CREATE TABLE public.t(a integer)", "17")?;
    let context = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY",
    )?
    .into_context();
    let sql = format!("ALTER TABLE public.t {operation} ROW LEVEL SECURITY");
    let analyzed = AlterTable::analyze(
        &test_helpers::public_analysis_statement(&sql, Dialect::postgres()),
        context,
    )?;
    let statement = analyzed.ast().alter_table_statement().unwrap();
    assert_eq!(
        statement.resolved_target(analyzed.context()),
        Some(test_helpers::table_name())
    );
    assert!(statement.validate_analysis().is_ok());
    let change = statement.commands()[0].row_security_change().unwrap();
    assert_eq!(change.action(), action);
    assert_eq!(change.outcome(), RowSecurityOutcome::applicable());
    let table = analyzed
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert!(table.row_security_enabled());
    assert!(table.row_security_forced());

    let applied = test_helpers::column_attributes_apply(analyzed.into_context(), &sql)?;
    assert!(applied.context().problems().is_empty());
    // Subsequent SQL analysis receives the catalog containing the completed change.
    let next = test_helpers::column_attributes_apply(applied.into_context(), "SELECT a FROM t")?;
    assert!(next.context().problems().is_empty());
    assert!(next.ast().select_statement().is_some());
    let table = next
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert_eq!(table.row_security_enabled(), enabled);
    assert_eq!(table.row_security_forced(), forced);
    Ok(())
}

#[test]
fn row_security_sequences_keep_the_flags_independent() -> testresult::TestResult {
    let mut context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
    let table = context.get_table(&test_helpers::table_name()).unwrap();
    assert!(!table.row_security_enabled());
    assert!(!table.row_security_forced());
    for (operations, enabled, forced) in [
        ("FORCE ROW LEVEL SECURITY", false, true),
        (
            "ENABLE ROW LEVEL SECURITY, DISABLE ROW LEVEL SECURITY",
            false,
            true,
        ),
        (
            "NO FORCE ROW LEVEL SECURITY, ENABLE ROW LEVEL SECURITY",
            true,
            false,
        ),
        (
            "ENABLE ROW LEVEL SECURITY, ENABLE ROW LEVEL SECURITY",
            true,
            false,
        ),
    ] {
        context =
            test_helpers::column_attributes_apply(context, &format!("ALTER TABLE t {operations}"))?
                .into_context();
        assert!(context.problems().is_empty());
        let table = context.get_table(&test_helpers::table_name()).unwrap();
        assert_eq!(table.row_security_enabled(), enabled);
        assert_eq!(table.row_security_forced(), forced);
    }
    Ok(())
}

#[rstest::rstest]
#[case::missing(
    "ALTER TABLE missing ENABLE ROW LEVEL SECURITY",
    RowSecurityOutcome::missing_target(),
    true
)]
#[case::skipped(
    "ALTER TABLE IF EXISTS missing FORCE ROW LEVEL SECURITY",
    RowSecurityOutcome::skipped(),
    false
)]
#[case::view(
    "ALTER TABLE IF EXISTS v DISABLE ROW LEVEL SECURITY",
    RowSecurityOutcome::invalid_target(Kind::view()),
    true
)]
fn row_security_target_outcomes(
    #[case] sql: &str,
    #[case] outcome: RowSecurityOutcome,
    #[case] diagnostic: bool,
) -> testresult::TestResult {
    let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
    let context =
        test_helpers::column_attributes_apply(context, "CREATE VIEW v AS SELECT a FROM t")?
            .into_context();
    let result = test_helpers::column_attributes_apply(context, sql)?;
    let statement = result.ast().alter_table_statement().unwrap();
    assert_eq!(statement.is_no_op(), outcome == RowSecurityOutcome::Skipped);
    assert_eq!(statement.validate_analysis().is_err(), diagnostic);
    assert!(statement.resolved_target(result.context()).is_none());
    assert_eq!(
        statement.commands()[0]
            .row_security_change()
            .unwrap()
            .outcome(),
        outcome
    );
    assert_eq!(result.context().problems().len(), usize::from(diagnostic));
    if diagnostic {
        assert_eq!(result.context().problems()[0].code(), "table_not_found");
    }
    let table = result
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert!(!table.row_security_enabled());
    assert!(!table.row_security_forced());
    Ok(())
}

#[rstest::rstest]
#[case::view("VIEW")]
#[case::sequence("SEQUENCE")]
#[case::index("INDEX")]
fn non_table_alter_cannot_change_a_table(#[case] kind: &str) -> testresult::TestResult {
    let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
    let result = test_helpers::column_attributes_apply(
        context,
        &format!("ALTER {kind} t ENABLE ROW LEVEL SECURITY"),
    )?;
    let statement = result.ast().alter_table_statement().unwrap();
    assert_eq!(
        statement.resolved_target(result.context()),
        Some(test_helpers::table_name())
    );
    assert!(statement.validate_analysis().is_err());
    assert_eq!(
        statement.commands()[0]
            .row_security_change()
            .unwrap()
            .outcome(),
        RowSecurityOutcome::invalid_statement_kind(),
    );
    assert_eq!(result.context().problems().len(), 1);
    assert_eq!(
        result.context().problems()[0].code(),
        "row_security_requires_table"
    );
    let table = result
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert!(!table.row_security_enabled());
    assert!(!table.row_security_forced());
    Ok(())
}

#[test]
fn mixed_passes_publish_together_after_analysis() -> testresult::TestResult {
    use crate::context::TableInfoWrite;

    let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
    let sql = test_helpers::public_analysis_statement(
        "ALTER TABLE t ENABLE ROW LEVEL SECURITY, ALTER a SET NOT NULL,
         FORCE ROW LEVEL SECURITY, ALTER a DROP NOT NULL, DISABLE ROW LEVEL SECURITY",
        Dialect::postgres(),
    );
    let (ast, mut context) = AlterTable::analyze(&sql, context)?.into_parts();
    let statement = ast.alter_table_statement().unwrap();
    assert_eq!(
        statement.resolved_target(&context),
        Some(test_helpers::table_name())
    );
    assert_eq!(statement.commands().len(), 5);
    assert_eq!(
        test_helpers::column(&context, "a").is_not_null(),
        Some(false)
    );
    let before = context.get_table(&test_helpers::table_name()).unwrap();
    assert!(!before.row_security_forced());
    assert!(before.alter_statements().is_empty());

    context.apply_alter_table(statement)?;
    let after = context.get_table(&test_helpers::table_name()).unwrap();
    assert_eq!(after.alter_statements().len(), 1);
    assert!(!after.row_security_enabled());
    assert!(after.row_security_forced());
    assert_eq!(
        test_helpers::column(&context, "a").is_not_null(),
        Some(true)
    );
    Ok(())
}

#[test]
fn rejected_companion_retains_security_outcome_without_publication() -> testresult::TestResult {
    let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
    let result = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t ALTER a SET NOT NULL, ENABLE ROW LEVEL SECURITY, ALTER missing SET NOT NULL",
    )?;
    let statement = result.ast().alter_table_statement().unwrap();
    assert!(statement.validate_analysis().is_err());
    assert_eq!(
        statement
            .commands()
            .last()
            .unwrap()
            .row_security_change()
            .unwrap()
            .outcome(),
        RowSecurityOutcome::applicable()
    );
    let table = result
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert!(table.alter_statements().is_empty());
    assert!(!table.row_security_enabled());
    assert_eq!(
        test_helpers::column(result.context(), "a").is_not_null(),
        Some(false)
    );
    Ok(())
}
