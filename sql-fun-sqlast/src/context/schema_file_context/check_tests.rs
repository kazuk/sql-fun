//! CHECK binding, catalog transitions and dependency propagation through public analysis.
use crate::{
    ast::{Column as AstColumn, Dialect, TableConstraint, TryFromWithTokens},
    context::{BaseParseContext, ParseContext, SequenceInfoRead, TableInfoRead},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterObjSubCommand, CheckColumnConstraint, ColumnConstraintTrait, ColumnDefinition,
        Constraint, PgBuiltInType, SemScalarExpr,
    },
    test_helpers,
};

#[test]
fn create_retains_all_checks_and_late_column_bindings() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE public.bounds(a integer, CHECK(a < b), b integer, CONSTRAINT named CHECK(bounds.b IS NULL), CHECK(NULL), CHECK('yes'))",
    )?;
    let table = pair.ast().as_create_table().unwrap();
    assert_eq!(table.checks().count(), 4);
    assert!(table.checks().all(|check| check.can_apply()));
    let check = table.constraint("named").unwrap().as_check().unwrap();
    assert_eq!(check.expression().get_type(), Some(PgBuiltInType::bool()));
    assert_eq!(
        test_helpers::table_columns(check.expression())?,
        [(table.id(), ColumnName::from("b"))]
    );
    assert!(
        table
            .constraint("named")
            .unwrap()
            .implicit_changes(table.name())?
            .is_empty()
    );
    assert_ne!(
        table
            .get_column_def(&ColumnName::from("a"))
            .unwrap()
            .is_not_null(),
        Some(true)
    );
    let context = pair.into_context();
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert_eq!(
        context
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .unwrap()
            .checks()
            .count(),
        4
    );
    Ok(())
}

#[rstest::rstest]
#[case::integer("a", "check_boolean_type")]
#[case::nested_integer("a AND true", "check_boolean_type")]
#[case::invalid_case("CASE WHEN a THEN true ELSE false END", "check_boolean_type")]
#[case::invalid_literal("'bad'", "check_boolean_literal")]
#[case::missing("missing IS NULL", "column_not_found_in_table")]
#[case::qualified_same_name("bounds.bounds IS NULL", "column_not_found_in_table")]
#[case::schema_qualified_same_name("public.bounds.bounds IS NULL", "column_not_found_in_table")]
#[case::wrong_table("absent.a IS NULL", "undefined_alias")]
#[case::parameter("$1", "check_parameter")]
#[case::subquery("(SELECT true)", "check_expression_placement")]
fn rejected_create_retains_expression_and_does_not_publish(
    #[case] expression: &str,
    #[case] diagnostic: &str,
    #[values(false, true)] inline: bool,
) -> testresult::TestResult {
    let declaration = if inline {
        "a integer CHECK"
    } else {
        "a integer, CHECK"
    };
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        &format!("CREATE TABLE public.bounds({declaration}({expression}))"),
    )?;
    let table = pair.ast().as_create_table().unwrap();
    assert!(!table.declarations_can_apply());
    if inline {
        let column = table.get_column_def(&ColumnName::from("a")).unwrap();
        let check = column.constraints()[0].as_check().unwrap();
        assert!(!check.can_apply());
        if matches!(diagnostic, "column_not_found_in_table" | "undefined_alias") {
            let SemScalarExpr::NullTest(test) = check.expr() else {
                panic!("expected retained IS NULL expression");
            };
            assert!(!test.argument().check_references_resolved());
            if diagnostic == "column_not_found_in_table" {
                assert_eq!(
                    test.argument().table_column_reference().unwrap().table_id(),
                    table.id()
                );
            }
        }
    } else {
        assert!(!table.checks().next().unwrap().can_apply());
    }
    let rejected = table.clone();
    let mut context = pair.into_context();
    assert!(
        context
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_none()
    );
    assert!(
        context
            .problems()
            .iter()
            .any(|problem| problem.code() == diagnostic),
        "{:?}",
        context.problems()
    );
    context.inner.problems.clear();
    assert!(rejected.prepare_creation(&mut context)?.is_none());
    assert!(
        context
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_none()
    );
    let pair =
        test_helpers::checks_apply(context, "CREATE TABLE public.later(a integer, CHECK(true))")?;
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "later"))
            .is_some()
    );
    Ok(())
}

#[test]
fn alter_retains_options_unnamed_checks_and_atomic_rejection() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE public.bounds(a integer, b integer)",
    )?;
    let pair = test_helpers::checks_apply(
        pair.into_context(),
        "ALTER TABLE public.bounds ADD CONSTRAINT ordered CHECK(a < b) NO INHERIT NOT VALID, ADD CHECK(NULL), ADD CHECK(true)",
    )?;
    let table = pair
        .context()
        .get_table_impl(&FullName::with_schema("public", "bounds"))
        .unwrap();
    assert_eq!(table.checks().count(), 3);
    let check = table.constraint("ordered").unwrap().as_check().unwrap();
    assert!(check.no_inherit());
    assert!(check.not_valid());
    assert!(!check.validated());
    assert_eq!(check.enforced(), None);
    let pair = test_helpers::checks_apply(
        pair.into_context(),
        "ALTER TABLE public.bounds ADD CONSTRAINT valid CHECK(a IS NULL), ADD CONSTRAINT invalid CHECK(a)",
    )?;
    assert!(
        pair.ast()
            .alter_table_statement()
            .unwrap()
            .validate_analysis()
            .is_err()
    );
    let table = pair
        .context()
        .get_table_impl(&FullName::with_schema("public", "bounds"))
        .unwrap();
    assert_eq!(table.checks().count(), 3);
    assert!(table.constraint("valid").is_none());
    Ok(())
}

#[test]
fn duplicate_check_names_retain_rejected_semantics() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE public.bounds(a integer, CONSTRAINT repeated CHECK(true), CONSTRAINT repeated CHECK(false))",
    )?;
    let table = pair.ast().as_create_table().unwrap();
    assert_eq!(table.checks().count(), 2);
    assert_eq!(table.checks().filter(|check| !check.can_apply()).count(), 1);
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_none()
    );
    Ok(())
}

#[test]
fn check_bindings_follow_renames_without_changing_frozen_layers() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer, b integer, CONSTRAINT ordered CHECK(a < b))",
    )?;
    let frozen = pair.into_context().freeze();
    let context = test_helpers::statements_layer(&frozen, std::path::Path::new("renames.sql"));
    let pair = test_helpers::checks_apply(
        context,
        "ALTER TABLE public.bounds RENAME COLUMN a TO first",
    )?;
    let pair = test_helpers::checks_apply(
        pair.into_context(),
        "ALTER TABLE public.bounds RENAME TO renamed",
    )?;
    let table = pair
        .context()
        .get_table_impl(&FullName::with_schema("public", "renamed"))
        .unwrap();
    let check = table.constraint("ordered").unwrap().as_check().unwrap();
    assert_eq!(check.table_id(), Some(table.id()));
    assert!(
        test_helpers::table_columns(check.expression())?
            .contains(&(table.id(), ColumnName::from("first")))
    );
    let original = frozen
        .get_table_impl(&FullName::with_schema("public", "bounds"))
        .unwrap();
    let original_check = original.constraint("ordered").unwrap().as_check().unwrap();
    assert!(
        test_helpers::table_columns(original_check.expression())?
            .contains(&(table.id(), ColumnName::from("a")))
    );
    assert!(original.get_column_def(&ColumnName::from("a")).is_some());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[rstest::rstest]
#[case::numeric("a")]
#[case::text("'abc'")]
#[case::cross_column("a IS NULL OR b IS NOT NULL")]
fn sqlite_truth_values_are_not_postgres_boolean_coercions(
    #[case] expression: &str,
) -> testresult::TestResult {
    let sql = format!("CREATE TABLE bounds(a integer, b integer, CHECK({expression}))");
    let pair = test_helpers::checks_apply(test_helpers::checks_context(Dialect::sqlite()), &sql)?;
    let table = pair.ast().as_create_table().unwrap();
    assert!(table.checks().next().unwrap().can_apply());
    assert!(
        pair.context().problems().is_empty(),
        "{:?}",
        pair.context().problems()
    );
    let oracle = ::rusqlite::Connection::open_in_memory()?;
    oracle.execute_batch(&sql)?;
    Ok(())
}

#[test]
fn legacy_constraint_entry_point_retains_completed_bindings() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer, b integer)",
    )?;
    let mut context = pair.into_context();
    let syntax = test_helpers::postgres_table_constraint(
        "ALTER TABLE bounds ADD CONSTRAINT ordered CHECK(a < b) NO INHERIT NOT VALID",
    );
    let requested = TableName::from(FullName::from_local_name("bounds"));
    let table = context.resolve_table_name(&requested).unwrap_or(requested);
    let analyzed = Constraint::from_ast_table(&syntax, &mut context, &table)?;
    let check = analyzed.as_check().unwrap();
    assert!(check.can_apply());
    assert!(check.no_inherit());
    assert!(check.not_valid());
    assert!(!check.validated());
    assert_eq!(
        check.table_id(),
        context
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .map(|table| table.id())
    );
    assert_eq!(check.expression().get_type(), Some(PgBuiltInType::bool()));
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    Ok(())
}

#[test]
fn create_not_valid_is_retained_but_effectively_validated() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer, CONSTRAINT positive CHECK(a < 10) NOT VALID)",
    )?;
    let check = pair
        .ast()
        .as_create_table()
        .unwrap()
        .constraint("positive")
        .unwrap()
        .as_check()
        .unwrap();
    assert!(check.can_apply());
    assert!(check.not_valid());
    assert!(check.validated());
    assert!(
        pair.context().problems().is_empty(),
        "{:?}",
        pair.context().problems()
    );
    Ok(())
}

#[test]
fn duplicate_names_within_one_alter_are_inapplicable_before_application() -> testresult::TestResult
{
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer)",
    )?;
    let pair = test_helpers::checks_apply(
        pair.into_context(),
        "ALTER TABLE bounds ADD CONSTRAINT repeated CHECK(true), ADD CONSTRAINT repeated CHECK(false)",
    )?;
    assert!(
        pair.ast()
            .alter_table_statement()
            .unwrap()
            .validate_analysis()
            .is_err()
    );
    assert_eq!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .unwrap()
            .checks()
            .count(),
        0
    );
    assert!(
        pair.context()
            .problems()
            .iter()
            .any(|problem| problem.code() == "check_duplicate_name")
    );
    Ok(())
}

#[test]
fn missing_alter_target_is_a_completed_failed_binding() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "ALTER TABLE missing ADD CHECK(true)",
    )?;
    let alter = pair.ast().alter_table_statement().unwrap();
    assert!(alter.validate_analysis().is_err());
    let [AlterObjSubCommand::AddConstraint(constraint)] = alter.commands().as_slice() else {
        panic!("retained ADD CHECK")
    };
    let check = constraint.as_check().unwrap();
    assert!(check.table_id().is_none());
    assert!(!check.can_apply());
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "missing"))
            .is_none()
    );
    Ok(())
}

#[rstest::rstest]
#[case::bare_row("a integer", "bounds IS NULL", "WholeRow")]
#[case::star_row("a integer", "bounds.* IS NULL", "WholeRow")]
#[case::shadowing_column("bounds integer", "bounds.bounds IS NULL", "ColumnRef")]
fn whole_row_lookup_preserves_column_qualification(
    #[case] columns: &str,
    #[case] expression: &str,
    #[case] binding: &str,
) -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        &format!("CREATE TABLE bounds({columns}, CHECK({expression}))"),
    )?;
    let check = pair
        .ast()
        .as_create_table()
        .unwrap()
        .checks()
        .next()
        .unwrap();
    assert!(check.can_apply());
    let expression = format!("{:?}", check.expression());
    assert!(expression.contains(binding), "{expression}");
    assert!(
        pair.context().problems().is_empty(),
        "{:?}",
        pair.context().problems()
    );
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_some()
    );
    Ok(())
}

#[rstest::rstest]
#[case::table_keys(
    "a integer, CONSTRAINT x UNIQUE(a), CONSTRAINT x UNIQUE(a), CONSTRAINT x CHECK(true)"
)]
#[case::column_keys(
    "a integer CONSTRAINT x UNIQUE, b integer CONSTRAINT x UNIQUE, CONSTRAINT x CHECK(true)"
)]
fn duplicate_keys_sharing_a_check_name_allow_later_statement_recovery(
    #[case] declarations: &str,
) -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        &format!("CREATE TABLE bounds({declarations})"),
    )?;
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_none()
    );
    assert!(
        pair.context()
            .problems()
            .iter()
            .any(|problem| problem.code() == "conflicting_creation")
    );
    let pair = test_helpers::checks_apply(
        pair.into_context(),
        "CREATE TABLE later(a integer, CHECK(true))",
    )?;
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "later"))
            .is_some()
    );
    Ok(())
}

#[test]
fn inline_checks_preserve_ownership_order_options_and_serialization() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer CONSTRAINT ordered CHECK(a < b) NO INHERIT DEFAULT 1 CHECK(NULL), b integer)",
    )?;
    let table = pair.ast().as_create_table().unwrap();
    assert!(table.declarations_can_apply());
    assert_eq!(table.checks().count(), 0);
    let column = table.get_column_def(&ColumnName::from("a")).unwrap();
    assert_ne!(column.is_not_null(), Some(true));
    let constraints = column.constraints();
    assert_eq!(constraints.len(), 3);
    assert!(constraints[1].as_default().is_some());
    let first = constraints[0].as_check().unwrap();
    assert_eq!(first.name(), Some("ordered"));
    assert!(first.can_apply());
    assert!(first.no_inherit());
    assert_eq!(first.enforced(), None);
    assert_eq!(constraints[0].column_name(), &ColumnName::from("a"));
    assert_eq!(
        test_helpers::table_columns(first.expr())?,
        [
            (table.id(), ColumnName::from("a")),
            (table.id(), ColumnName::from("b"))
        ]
    );
    assert!(::serde_json::to_value(first).is_err());
    let constant = constraints[2].as_check().unwrap();
    let encoded = ::serde_json::to_value(constant)?;
    assert!(encoded.get("table_name").is_some());
    assert!(encoded.get("column_name").is_some());
    assert!(encoded.get("expr").is_some());
    let decoded: CheckColumnConstraint = ::serde_json::from_value(encoded.clone())?;
    assert_eq!(::serde_json::to_value(&decoded)?, encoded);
    let mut old = encoded;
    old.as_object_mut().unwrap().remove("analysis");
    let old: CheckColumnConstraint = ::serde_json::from_value(old)?;
    assert!(!old.can_apply());
    assert!(constraints[2].as_check().unwrap().can_apply());
    assert!(
        pair.context().problems().is_empty(),
        "{:?}",
        pair.context().problems()
    );
    Ok(())
}

#[rstest::rstest]
#[case::same_column("a integer CONSTRAINT repeated CHECK(true) CONSTRAINT repeated CHECK(false)")]
#[case::different_column(
    "a integer CONSTRAINT repeated CHECK(true), b integer CONSTRAINT repeated CHECK(false)"
)]
#[case::table_check("a integer CONSTRAINT repeated CHECK(true), CONSTRAINT repeated CHECK(false)")]
#[case::table_key("a integer CONSTRAINT repeated CHECK(true), CONSTRAINT repeated UNIQUE(a)")]
#[case::inline_reference(
    "a integer CONSTRAINT repeated REFERENCES parent(id) CONSTRAINT repeated CHECK(true)"
)]
#[case::later_reference(
    "a integer CONSTRAINT repeated CHECK(true) CONSTRAINT repeated REFERENCES parent(id)"
)]
#[case::other_column_reference(
    "a integer CONSTRAINT repeated CHECK(true), b integer CONSTRAINT repeated REFERENCES parent(id)"
)]
#[case::table_check_reference(
    "a integer CONSTRAINT repeated REFERENCES parent(id), CONSTRAINT repeated CHECK(true)"
)]

fn inline_duplicate_names_retain_rejected_declarations(
    #[case] columns: &str,
) -> testresult::TestResult {
    let context = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE parent(id integer PRIMARY KEY)",
    )?
    .into_context();
    let pair = test_helpers::checks_apply(context, &format!("CREATE TABLE bounds({columns})"))?;
    assert!(
        !pair
            .ast()
            .as_create_table()
            .unwrap()
            .declarations_can_apply()
    );
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_none()
    );
    assert!(
        pair.context()
            .problems()
            .iter()
            .any(|problem| problem.code() == "check_duplicate_name")
    );
    Ok(())
}

#[test]
fn inline_cross_column_bindings_follow_renames_and_keep_frozen_layer() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer CHECK(a < b), b integer)",
    )?;
    let frozen = pair.into_context().freeze();
    let context =
        test_helpers::statements_layer(&frozen, std::path::Path::new("inline-renames.sql"));
    let pair =
        test_helpers::checks_apply(context, "ALTER TABLE bounds RENAME COLUMN b TO upper_bound")?;
    let pair = test_helpers::checks_apply(
        pair.into_context(),
        "ALTER TABLE bounds RENAME COLUMN a TO lower_bound",
    )?;
    let pair =
        test_helpers::checks_apply(pair.into_context(), "ALTER TABLE bounds RENAME TO renamed")?;
    let table = pair
        .context()
        .get_table_impl(&FullName::with_schema("public", "renamed"))
        .unwrap();
    let column = table
        .get_column_def(&ColumnName::from("lower_bound"))
        .unwrap();
    assert_eq!(
        column.constraints()[0].column_name(),
        &ColumnName::from("lower_bound")
    );
    let check = column.constraints()[0].as_check().unwrap();
    assert_eq!(
        test_helpers::table_columns(check.expr())?,
        [
            (table.id(), ColumnName::from("lower_bound")),
            (table.id(), ColumnName::from("upper_bound"))
        ]
    );
    assert!(check.can_apply());
    let original = frozen
        .get_table_impl(&FullName::with_schema("public", "bounds"))
        .unwrap();
    assert!(original.get_column_def(&ColumnName::from("a")).is_some());
    assert!(original.get_column_def(&ColumnName::from("b")).is_some());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[rstest::rstest]
#[case::numeric("a")]
#[case::constant("2")]
#[case::null("NULL")]
#[case::text("'abc'")]
#[case::cross_column("a IS NULL OR b IS NOT NULL")]
fn sqlite_inline_checks_keep_sqlite_truth_rules(
    #[case] expression: &str,
) -> testresult::TestResult {
    let sql = format!("CREATE TABLE bounds(a integer CHECK({expression}), b integer)");
    let pair = test_helpers::checks_apply(test_helpers::checks_context(Dialect::sqlite()), &sql)?;
    let table = pair.ast().as_create_table().unwrap();
    let check = table
        .get_column_def(&ColumnName::from("a"))
        .unwrap()
        .constraints()[0]
        .as_check()
        .unwrap();
    assert!(check.can_apply());
    assert!(
        pair.context().problems().is_empty(),
        "{:?}",
        pair.context().problems()
    );
    let oracle = ::rusqlite::Connection::open_in_memory()?;
    oracle.execute_batch(&sql)?;
    Ok(())
}

#[test]
fn legacy_inline_entry_point_binds_existing_row_and_retains_options() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::checks_context(Dialect::postgres()),
        "CREATE TABLE bounds(a integer, b integer)",
    )?;
    let syntax = test_helpers::postgres_constraint(
        "ALTER TABLE bounds ADD CONSTRAINT ordered CHECK(a < b) NO INHERIT",
    );
    let syntax = TableConstraint::try_from_with_tokens(&syntax, &::sql_fun_core::IVec::default())?;
    let (check, context) = CheckColumnConstraint::from_ast_legacy_inline(
        &syntax,
        pair.into_context(),
        &TableName::from(FullName::from_local_name("bounds")),
        &ColumnName::from("a"),
    )?;
    assert!(check.can_apply());
    assert!(check.no_inherit());
    assert_eq!(check.name(), Some("ordered"));
    assert!(check.expr().check_references_resolved());
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    Ok(())
}

#[rstest::rstest]
#[case::valid("a IS NOT NULL", true)]
#[case::invalid_type("a", false)]
#[case::missing("missing IS NULL", false)]
fn standalone_column_analysis_includes_its_own_declared_row(
    #[case] expression: &str,
    #[case] applicable: bool,
) -> testresult::TestResult {
    let syntax = test_helpers::postgres_column(&format!(
        "CREATE TABLE bounds(a integer CHECK({expression}))"
    ));
    let syntax = AstColumn::try_from_with_tokens(&syntax, &::sql_fun_core::IVec::default())?;
    let (column, _) = ColumnDefinition::from_ast_and_report(
        &syntax,
        test_helpers::checks_context(Dialect::postgres()),
        &TableName::from(FullName::with_schema("public", "bounds")),
    )?;
    assert_eq!(column.declaration_can_apply(), applicable);
    assert_eq!(
        column.constraints()[0].as_check().unwrap().can_apply(),
        applicable
    );
    Ok(())
}

#[test]
fn rejected_inline_check_does_not_publish_serial_dependencies() -> testresult::TestResult {
    let pair = test_helpers::checks_apply(
        test_helpers::serial_context(),
        "CREATE TABLE bounds(a serial CHECK(missing IS NULL))",
    )?;
    assert!(
        !pair
            .ast()
            .as_create_table()
            .unwrap()
            .declarations_can_apply()
    );
    assert!(
        pair.context()
            .get_table_impl(&FullName::with_schema("public", "bounds"))
            .is_none()
    );
    assert!(
        pair.context()
            .get_sequence_impl(&FullName::with_schema("public", "bounds_a_seq"))
            .is_none()
    );
    Ok(())
}
