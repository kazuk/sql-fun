//! Enduring parser-to-semantics and schema-chain coverage without database dependencies.

use crate::{
    context::ParseContext,
    names::{FullName, TableName},
    sem::{Kind, problem::IndexProblemKind},
    test_helpers::set_search_path as configure_search_path,
};

#[rstest::rstest]
#[case::fillfactor("SET (fillfactor=75)", Some(75), None, None)]
#[case::fillfactor_min("SET (fillfactor=10)", Some(10), None, None)]
#[case::fillfactor_max("SET (fillfactor=100)", Some(100), None, None)]
#[case::rounded("SET (fillfactor=75.5)", Some(76), None, None)]
#[case::hex("SET (fillfactor='0x4b')", Some(75), None, None)]
#[case::binary("SET (fillfactor='0b1001011')", Some(75), None, None)]
#[case::rounded_even("SET (fillfactor=74.5)", Some(74), None, None)]
#[case::octal("SET (fillfactor='075')", Some(61), None, None)]
#[case::deduplicate("SET (deduplicate_items=off)", None, Some(false), None)]
#[case::bare_boolean("SET (deduplicate_items)", None, Some(true), None)]
#[case::boolean_prefix("SET (deduplicate_items=of)", None, Some(false), None)]
#[case::scale("SET (vacuum_cleanup_index_scale_factor=0.2)", None, None, Some(0.2))]
#[case::hex_scale(
    "SET (vacuum_cleanup_index_scale_factor='0x1p-1')",
    None,
    None,
    Some(0.5)
)]
#[case::exact_hex_subnormal(
    "SET (vacuum_cleanup_index_scale_factor='0x1p-1074')",
    None,
    None,
    Some(f64::from_bits(1))
)]
#[case::scale_max(
    "SET (vacuum_cleanup_index_scale_factor=10000000000)",
    None,
    None,
    Some(1e10)
)]
#[case::unknown_reset("RESET (unknown_option)", None, None, None)]
#[case::toast("SET (toast.fillfactor=75)", None, None, None)]
fn applies_storage_parameters(
    #[case] command: &str,
    #[case] fillfactor: Option<i32>,
    #[case] deduplicate: Option<bool>,
    #[case] scale: Option<f64>,
) -> testresult::TestResult {
    let result = test_helpers::alter(test_helpers::alter_index_catalog()?, command)?;
    let statement = result.ast().as_alter_index().expect("ALTER INDEX");
    assert!(
        statement.is_applicable(),
        "{:?}",
        result.context().problems()
    );
    assert!(!statement.is_skipped());
    assert_eq!(
        statement.target().unwrap().requested(),
        &FullName::from_local_name("idx")
    );
    assert_eq!(
        statement.target().unwrap().index_name(),
        Some(&test_helpers::index_name())
    );
    assert_eq!(statement.target().unwrap().kind(), Some(Kind::index()));
    let change = statement.operations()[0]
        .storage_change()
        .expect("storage operation");
    assert_eq!(change.parameters().len(), 1);
    let index = test_helpers::alter_index_index(result.context());
    assert_eq!(index.access_method(), "btree");
    assert_eq!(test_helpers::fillfactor(result.context()), fillfactor);
    assert_eq!(test_helpers::deduplicate(index), deduplicate);
    assert_eq!(test_helpers::scale(index), scale);
    assert!(result.context().problems().is_empty());
    Ok(())
}

#[rstest::rstest]
#[case::low_fillfactor("SET (fillfactor=9)", IndexProblemKind::invalid_value())]
#[case::high_fillfactor("SET (fillfactor=101)", IndexProblemKind::invalid_value())]
#[case::no_integer("SET (fillfactor)", IndexProblemKind::invalid_value())]
#[case::wrong_integer("SET (fillfactor=abc)", IndexProblemKind::invalid_value())]
#[case::wrong_boolean("SET (deduplicate_items=o)", IndexProblemKind::invalid_value())]
#[case::array_boolean("SET (deduplicate_items=off[])", IndexProblemKind::invalid_value())]
#[case::boolean_whitespace("SET (deduplicate_items=' true ')", IndexProblemKind::invalid_value())]
#[case::negative_scale(
    "SET (vacuum_cleanup_index_scale_factor=-1)",
    IndexProblemKind::invalid_value()
)]
#[case::high_scale(
    "SET (vacuum_cleanup_index_scale_factor=10000000001)",
    IndexProblemKind::invalid_value()
)]
#[case::underflow_scale(
    "SET (vacuum_cleanup_index_scale_factor='1e-9999')",
    IndexProblemKind::invalid_value()
)]
#[case::invalid_octal("SET (fillfactor='078')", IndexProblemKind::invalid_value())]
#[case::nan_scale(
    "SET (vacuum_cleanup_index_scale_factor='NaN')",
    IndexProblemKind::invalid_value()
)]
#[case::infinite_scale(
    "SET (vacuum_cleanup_index_scale_factor='Infinity')",
    IndexProblemKind::invalid_value()
)]
#[case::unknown("SET (fastupdate=on)", IndexProblemKind::unknown_parameter())]
#[case::namespace("SET (xyz.fillfactor=70)", IndexProblemKind::invalid_namespace())]
#[case::duplicate(
    "SET (fillfactor=70,fillfactor=80)",
    IndexProblemKind::duplicate_parameter()
)]
#[case::later_invalid(
    "SET (fillfactor=70), SET (deduplicate_items=o)",
    IndexProblemKind::invalid_value()
)]
#[case::normal_column(
    "ALTER COLUMN 1 SET STATISTICS 100",
    IndexProblemKind::non_expression_column()
)]
#[case::included(
    "ALTER COLUMN 3 SET STATISTICS 100",
    IndexProblemKind::included_column()
)]
#[case::too_many(
    "ALTER COLUMN 4 SET STATISTICS 100",
    IndexProblemKind::invalid_column()
)]
#[case::negative_target(
    "ALTER COLUMN 2 SET STATISTICS -2",
    IndexProblemKind::statistics_too_low()
)]
#[case::atomic_statistics(
    "SET (fillfactor=70), ALTER COLUMN 1 SET STATISTICS 100",
    IndexProblemKind::non_expression_column()
)]
fn rejects_without_changing_the_catalog(
    #[case] command: &str,
    #[case] kind: IndexProblemKind,
) -> testresult::TestResult {
    let catalog = test_helpers::alter_index_catalog()?;
    let result = test_helpers::alter(catalog, command)?;
    let statement = result.ast().as_alter_index().expect("retained ALTER INDEX");
    assert!(!statement.is_applicable());
    assert!(!statement.is_skipped());
    assert_eq!(
        statement.target().unwrap().index_name(),
        Some(&test_helpers::index_name())
    );
    assert_eq!(result.context().problems().len(), 1);
    assert_eq!(
        result.context().problems()[0]
            .index_problem()
            .unwrap()
            .kind(),
        kind
    );
    assert!(
        !result.context().problems()[0]
            .index_problem()
            .unwrap()
            .is_warning()
    );
    assert!(!statement.operations().is_empty());
    let index = test_helpers::alter_index_index(result.context());
    assert!(index.storage_parameter("fillfactor").is_none());
    assert!(index.statistics_target(2).is_none());
    let continued = test_helpers::alter(result.into_context(), "SET (fillfactor=85)")?;
    assert!(continued.ast().as_alter_index().unwrap().is_applicable());
    assert_eq!(test_helpers::fillfactor(continued.context()), Some(85));
    Ok(())
}

#[rstest::rstest]
#[case::zero(0, Some(0), false)]
#[case::normal(100, Some(100), false)]
#[case::maximum(10000, Some(10000), false)]
#[case::clamped(10001, Some(10000), true)]
#[case::reset(-1, None, false)]
fn statistics_retain_requested_and_effective_values(
    #[case] requested: i32,
    #[case] expected: Option<i32>,
    #[case] warned: bool,
) -> testresult::TestResult {
    let context = test_helpers::alter(
        test_helpers::alter_index_catalog()?,
        "ALTER COLUMN 2 SET STATISTICS 250",
    )?
    .into_context();
    let result = test_helpers::alter(
        context,
        &format!("ALTER COLUMN 2 SET STATISTICS {requested}"),
    )?;
    let statement = result.ast().as_alter_index().unwrap();
    assert!(statement.is_applicable());
    let statistics = statement.operations()[0].statistics_change().unwrap();
    assert_eq!(statistics.column(), 2);
    assert_eq!(statistics.requested_target(), requested);
    assert_eq!(statistics.effective_target(), Some(requested.min(10000)));
    assert_eq!(
        test_helpers::alter_index_index(result.context()).statistics_target(2),
        expected
    );
    assert_eq!(result.context().problems().len(), usize::from(warned));
    if warned {
        let problem = result.context().problems()[0].index_problem().unwrap();
        assert!(problem.is_warning());
        assert_eq!(problem.kind(), IndexProblemKind::statistics_clamped());
        assert_eq!(problem.column(), Some(2));
        assert_eq!(problem.value(), Some("10001"));
    }
    Ok(())
}

#[rstest::rstest]
#[case::known("RESET (fillfactor=70)")]
#[case::unknown("RESET (unknown=70)")]
#[case::namespace("RESET (xyz.fillfactor=70)")]
#[case::toast("RESET (toast.fillfactor=70)")]
#[case::atomic("RESET (fillfactor), RESET (deduplicate_items=on)")]
fn reset_values_retain_failure_and_leave_existing_settings_unchanged(
    #[case] command: &str,
) -> testresult::TestResult {
    let original = test_helpers::alter(
        test_helpers::alter_index_catalog()?,
        "SET (fillfactor=65, deduplicate_items=off)",
    )?;
    let result = test_helpers::alter(original.into_context(), command)?;
    let statement = result.ast().as_alter_index().expect("retained ALTER INDEX");
    assert!(!statement.is_applicable());
    assert_eq!(result.context().problems().len(), 1);
    let problem = result.context().problems()[0].index_problem().unwrap();
    assert_eq!(problem.kind(), IndexProblemKind::reset_value());
    assert!(!problem.is_warning());
    assert!(problem.value().is_some());
    assert_eq!(test_helpers::fillfactor(result.context()), Some(65));
    assert_eq!(
        test_helpers::deduplicate(test_helpers::alter_index_index(result.context())),
        Some(false)
    );
    let continued = test_helpers::alter(result.into_context(), "SET (fillfactor=85)")?;
    assert!(continued.ast().as_alter_index().unwrap().is_applicable());
    assert_eq!(test_helpers::fillfactor(continued.context()), Some(85));
    Ok(())
}

#[rstest::rstest]
#[case::unknown_namespace("RESET (xyz.fillfactor)")]
#[case::toast("RESET (toast.fillfactor)")]
#[case::unknown_name("RESET (xyz.unknown)")]
fn namespaced_resets_preserve_existing_settings(#[case] command: &str) -> testresult::TestResult {
    let original =
        test_helpers::alter(test_helpers::alter_index_catalog()?, "SET (fillfactor=65)")?;
    let result = test_helpers::alter(original.into_context(), command)?;
    let statement = result.ast().as_alter_index().expect("retained ALTER INDEX");
    assert!(statement.is_applicable());
    assert!(result.context().problems().is_empty());
    let change = statement.operations()[0].storage_change().unwrap();
    assert!(change.is_reset());
    assert!(change.parameters()[0].namespace().is_some());
    assert_eq!(test_helpers::fillfactor(result.context()), Some(65));
    Ok(())
}

#[test]
fn reset_and_repeated_changes_preserve_unrelated_settings() -> testresult::TestResult {
    let result = test_helpers::alter(
        test_helpers::alter_index_catalog()?,
        "SET (fillfactor=70, deduplicate_items=off), SET (fillfactor=80), ALTER COLUMN 2 SET STATISTICS 25",
    )?;
    assert!(result.ast().as_alter_index().unwrap().is_applicable());
    let result = test_helpers::alter(result.into_context(), "RESET (fillfactor, fillfactor)")?;
    assert!(
        result.ast().as_alter_index().unwrap().operations()[0]
            .storage_change()
            .unwrap()
            .is_reset()
    );
    assert_eq!(test_helpers::fillfactor(result.context()), None);
    assert_eq!(
        test_helpers::deduplicate(test_helpers::alter_index_index(result.context())),
        Some(false)
    );
    assert_eq!(
        test_helpers::alter_index_index(result.context()).statistics_target(2),
        Some(25)
    );
    assert_eq!(
        result
            .context()
            .as_catalog()
            .indexes_for_table(&TableName::from(FullName::with_schema("public", "items")))
            .len(),
        1
    );
    Ok(())
}

#[rstest::rstest]
#[case::missing("ALTER INDEX absent SET (fillfactor=70)", true, false)]
#[case::skip_missing("ALTER INDEX IF EXISTS absent SET (fillfactor=70)", true, true)]
#[case::wrong_kind("ALTER INDEX items SET (fillfactor=70)", false, false)]
#[case::wrong_kind_if_exists("ALTER INDEX IF EXISTS items SET (fillfactor=70)", false, true)]
fn retains_target_failure_and_skip_outcomes(
    #[case] sql: &str,
    #[case] missing: bool,
    #[case] if_exists: bool,
) -> testresult::TestResult {
    let result = test_helpers::alter_index_statement(test_helpers::alter_index_catalog()?, sql)?;
    let statement = result.ast().as_alter_index().unwrap();
    assert_eq!(statement.target().unwrap().is_missing(), missing);
    assert_eq!(statement.if_exists(), if_exists);
    assert_eq!(statement.is_skipped(), missing && if_exists);
    assert!(!statement.is_applicable());
    assert!(statement.target().unwrap().index_name().is_none());
    assert_eq!(
        statement.target().unwrap().kind(),
        if missing { None } else { Some(Kind::table()) }
    );
    assert_eq!(statement.operations().len(), 1);
    assert_eq!(
        result.context().problems().len(),
        usize::from(!(missing && if_exists))
    );
    assert_eq!(test_helpers::fillfactor(result.context()), None);
    if !missing {
        assert_eq!(
            statement.target().unwrap().relation_name(),
            Some(&FullName::with_schema("public", "items"))
        );
        assert_eq!(
            result.context().problems()[0]
                .index_problem()
                .unwrap()
                .kind(),
            IndexProblemKind::wrong_kind()
        );
    } else if !if_exists {
        assert_eq!(
            result.context().problems()[0]
                .index_problem()
                .unwrap()
                .kind(),
            IndexProblemKind::missing_target()
        );
    }
    assert!(
        test_helpers::alter(result.into_context(), "SET (fillfactor=80)")?
            .ast()
            .as_alter_index()
            .unwrap()
            .is_applicable()
    );
    Ok(())
}

#[test]
fn respects_wrong_kind_search_path_shadowing_and_qualification() -> testresult::TestResult {
    let context = test_helpers::alter_index_seed(
        "CREATE TABLE a.idx(id integer); CREATE TABLE b.items(id integer); CREATE INDEX idx ON b.items(id)",
    )?;
    let mut context = context;
    configure_search_path(&mut context, &["a", "b"]);
    let result = test_helpers::alter_index_statement(
        context,
        "ALTER INDEX IF EXISTS idx SET (fillfactor=70)",
    )?;
    let target = result.ast().as_alter_index().unwrap().target().unwrap();
    assert_eq!(target.kind(), Some(Kind::table()));
    assert_eq!(
        target.relation_name(),
        Some(&FullName::with_schema("a", "idx"))
    );
    assert!(
        result
            .context()
            .as_catalog()
            .get_index_impl(&FullName::with_schema("b", "idx"))
            .unwrap()
            .storage_parameter("fillfactor")
            .is_none()
    );
    let result = test_helpers::alter_index_statement(
        result.into_context(),
        "ALTER INDEX b.idx SET (fillfactor=80)",
    )?;
    assert_eq!(
        result
            .ast()
            .as_alter_index()
            .unwrap()
            .target()
            .unwrap()
            .index_name(),
        Some(&FullName::with_schema("b", "idx"))
    );
    assert!(result.ast().as_alter_index().unwrap().is_applicable());
    Ok(())
}

#[test]
fn quoted_identity_and_catalog_layers_preserve_parent_and_sibling() -> testresult::TestResult {
    let context = test_helpers::alter_index_seed(
        r#"CREATE TABLE "a.b".items(id integer); CREATE INDEX "Mixed.Index" ON "a.b".items(id) WITH (fillfactor=65, deduplicate_items=off)"#,
    )?;
    let parent = context.freeze();
    let child = test_helpers::alter_index_child(&parent);
    let result = test_helpers::alter_index_statement(
        child,
        r#"ALTER INDEX "a.b"."Mixed.Index" SET (fillfactor=75)"#,
    )?;
    let name = FullName::with_schema("a.b", "Mixed.Index");
    assert_eq!(
        result
            .ast()
            .as_alter_index()
            .unwrap()
            .target()
            .unwrap()
            .index_name(),
        Some(&name)
    );
    assert_eq!(test_helpers::named_fillfactor(&parent, &name), Some(65));
    assert_eq!(
        test_helpers::named_fillfactor(result.context(), &name),
        Some(75)
    );
    assert_eq!(
        test_helpers::named_fillfactor(&test_helpers::alter_index_child(&parent), &name),
        Some(65)
    );
    let frozen = result.into_context().freeze();
    assert_eq!(test_helpers::named_fillfactor(&frozen, &name), Some(75));
    let result = test_helpers::alter_index_statement(
        test_helpers::alter_index_child(&frozen),
        r#"ALTER INDEX "a.b"."Mixed.Index" SET (fillfactor=80), SET (fillfactor=2)"#,
    )?;
    assert!(!result.ast().as_alter_index().unwrap().is_applicable());
    assert_eq!(
        test_helpers::named_fillfactor(result.context(), &name),
        Some(75)
    );
    assert_eq!(test_helpers::named_fillfactor(&frozen, &name), Some(75));
    Ok(())
}

#[test]
fn create_settings_reach_the_existing_index_definition() -> testresult::TestResult {
    let context = test_helpers::alter_index_seed(
        "CREATE TABLE items(id integer); CREATE INDEX idx ON items(id) WITH (fillfactor=70, deduplicate_items=off, vacuum_cleanup_index_scale_factor=0.5)",
    )?;
    let index = test_helpers::alter_index_index(&context);
    assert_eq!(test_helpers::fillfactor(&context), Some(70));
    assert_eq!(test_helpers::deduplicate(index), Some(false));
    assert_eq!(test_helpers::scale(index), Some(0.5));
    let result = test_helpers::alter(context, "RESET (fillfactor)")?;
    assert_eq!(test_helpers::fillfactor(result.context()), None);
    Ok(())
}

#[test]
fn statistics_preserve_a_non_btree_access_method() -> testresult::TestResult {
    let context = test_helpers::alter_index_seed(
        "CREATE TABLE items(id integer); CREATE INDEX idx ON items USING hash ((1))",
    )?;
    let result = test_helpers::alter(context, "ALTER COLUMN 1 SET STATISTICS 100")?;
    assert!(result.ast().as_alter_index().unwrap().is_applicable());
    assert_eq!(
        test_helpers::alter_index_index(result.context()).access_method(),
        "hash"
    );
    assert_eq!(
        test_helpers::alter_index_index(result.context()).statistics_target(1),
        Some(100)
    );
    Ok(())
}

use crate::test_helpers;

#[rstest::rstest]
#[case::zero("ALTER INDEX idx ALTER COLUMN 0 SET STATISTICS 100")]
#[case::ordinal_limit("ALTER INDEX idx ALTER COLUMN 32768 SET STATISTICS 100")]
fn parser_rejects_column_numbers_outside_the_postgresql_syntax_range(#[case] sql: &str) {
    assert!(crate::test_helpers::postgres_syntax_rejected(sql));
}

#[test]
fn altered_unique_partial_index_remains_an_insert_conflict_arbiter() -> testresult::TestResult {
    let context = test_helpers::alter(
        test_helpers::alter_index_catalog()?,
        "SET (fillfactor=75), ALTER COLUMN 2 SET STATISTICS 100",
    )?
    .into_context();
    let result = test_helpers::alter_index_statement(
        context,
        "INSERT INTO items(a,b) VALUES (1,2) ON CONFLICT (a,(1)) WHERE a IS NOT NULL DO NOTHING",
    )?;
    assert!(
        result.context().problems().is_empty(),
        "{:?}",
        result.context().problems()
    );
    let insert = result.ast().as_insert().unwrap();
    let arbiters = insert.conflicts()[0]
        .arbiter()
        .arbiters()
        .expect("matching unique partial index");
    assert_eq!(arbiters.len(), 1);
    assert_eq!(arbiters[0].index_name(), Some(&test_helpers::index_name()));
    assert_eq!(test_helpers::fillfactor(result.context()), Some(75));
    // The included-column boundary also survives the replacement.
    let result = test_helpers::alter(result.into_context(), "ALTER COLUMN 3 SET STATISTICS 50")?;
    assert_eq!(
        result.context().problems()[0]
            .index_problem()
            .unwrap()
            .kind(),
        IndexProblemKind::included_column()
    );
    Ok(())
}

#[test]
fn retained_options_and_rendered_diagnostics_describe_the_rejected_statement()
-> testresult::TestResult {
    let result = test_helpers::alter(
        test_helpers::alter_index_catalog()?,
        "SET (fillfactor=70,deduplicate_items=o)",
    )?;
    let statement = result.ast().as_alter_index().unwrap();
    let storage = statement.operations()[0].storage_change().unwrap();
    assert_eq!(storage.parameters()[0].name(), "fillfactor");
    assert_eq!(storage.parameters()[0].value(), Some("70"));
    assert_eq!(storage.parameters()[0].namespace(), None);
    let problem = result.context().problems()[0].index_problem().unwrap();
    assert_eq!(
        problem.name().as_str(),
        test_helpers::index_name().to_string()
    );
    assert_eq!(problem.parameter_name(), Some("deduplicate_items"));
    assert_eq!(problem.value(), Some("o"));
    assert_eq!(problem.column(), None);
    let metadata = result.context().problems()[0]
        .render_metadata()
        .expect("index diagnostic metadata");
    assert_eq!(
        result.context().problems()[0].code(),
        "index_invalid_alteration"
    );
    assert!(metadata.message().contains("deduplicate_items"));
    assert_eq!(test_helpers::fillfactor(result.context()), None);
    Ok(())
}

#[test]
fn rename_moves_the_first_visible_index_within_its_schema() -> testresult::TestResult {
    let mut context = test_helpers::alter_index_seed(
        "CREATE TABLE a.items(id integer); CREATE TABLE b.items(id integer);
         CREATE INDEX idx ON a.items(id); CREATE INDEX idx ON b.items(id);
         CREATE TABLE b.renamed(id integer)",
    )?;
    configure_search_path(&mut context, &["a", "b"]);
    let result = test_helpers::alter_index_statement(context, "ALTER INDEX idx RENAME TO renamed")?;
    let statement = result.ast().as_alter_index().unwrap();
    assert!(statement.is_applicable());
    assert_eq!(
        statement.target().unwrap().index_name(),
        Some(&FullName::with_schema("a", "idx")),
    );
    assert!(
        result
            .context()
            .as_catalog()
            .get_index_impl(&FullName::with_schema("a", "idx"))
            .is_none()
    );
    assert!(
        result
            .context()
            .as_catalog()
            .get_index_impl(&FullName::with_schema("a", "renamed"))
            .is_some()
    );

    let next = test_helpers::alter_index_statement(
        result.into_context(),
        "ALTER INDEX idx SET (fillfactor = 80)",
    )?;
    let statement = next.ast().as_alter_index().unwrap();
    assert!(statement.is_applicable());
    assert_eq!(
        statement.target().unwrap().index_name(),
        Some(&FullName::with_schema("b", "idx")),
    );
    Ok(())
}

#[test]
fn extension_dependency_survives_updates_and_controls_extension_drop() -> testresult::TestResult {
    let context = test_helpers::postgres(
        "CREATE EXTENSION bundle; CREATE TABLE items (id integer); CREATE INDEX idx ON items(id);",
    )?;
    let initial_id = context
        .as_catalog()
        .extension_definition("bundle")
        .unwrap()
        .id();
    let context = test_helpers::apply(
        context,
        "ALTER INDEX idx DEPENDS ON EXTENSION bundle;
         ALTER INDEX idx DEPENDS ON EXTENSION bundle;
         ALTER INDEX idx SET (fillfactor=80);
         ALTER INDEX idx RENAME TO renamed;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    let parent = context.freeze();
    let dropped = test_helpers::apply(
        test_helpers::schema_creation_child(parent.clone()),
        "DROP EXTENSION bundle RESTRICT; CREATE EXTENSION bundle;",
    )?;
    assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
    assert!(
        dropped
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "renamed"))
            .is_none()
    );
    assert!(
        dropped
            .as_catalog()
            .get_table_impl(&FullName::with_schema("public", "items"))
            .is_some()
    );
    assert_ne!(
        dropped
            .as_catalog()
            .extension_definition("bundle")
            .unwrap()
            .id(),
        initial_id
    );
    assert!(
        parent
            .catalog()
            .get_index_impl(&FullName::with_schema("public", "renamed"))
            .is_some()
    );
    Ok(())
}

#[test]
fn extension_dependency_on_constraint_index_requires_cascade() -> testresult::TestResult {
    let context = test_helpers::postgres(
        "CREATE EXTENSION bundle; CREATE TABLE items (id integer CONSTRAINT items_pkey PRIMARY KEY);
         ALTER INDEX items_pkey DEPENDS ON EXTENSION bundle;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    let parent = context.freeze();
    let rejected = test_helpers::apply(
        test_helpers::schema_creation_child(parent.clone()),
        "DROP EXTENSION bundle RESTRICT;",
    )?;
    assert_eq!(rejected.problems().len(), 1);
    assert!(rejected.as_catalog().extension_exists("bundle"));
    assert!(
        rejected
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "items_pkey"))
            .is_some()
    );
    let dropped = test_helpers::apply(
        test_helpers::schema_creation_child(parent),
        "DROP EXTENSION bundle CASCADE;",
    )?;
    assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
    assert!(
        dropped
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "items_pkey"))
            .is_none()
    );
    assert!(
        dropped
            .as_catalog()
            .get_table_impl(&FullName::with_schema("public", "items"))
            .is_some()
    );
    Ok(())
}

#[test]
fn partition_index_removal_checks_all_scheduled_owners() -> testresult::TestResult {
    let context = test_helpers::postgres(
        "CREATE EXTENSION bundle;
         CREATE TABLE p (id integer) PARTITION BY RANGE (id);
         CREATE INDEX pi ON p(id);
         CREATE TABLE c (id integer);
         ALTER TABLE p ATTACH PARTITION c FOR VALUES FROM (0) TO (10);
         ALTER INDEX c_id_idx DEPENDS ON EXTENSION bundle;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    let parent = context.freeze();
    for behavior in ["RESTRICT", "CASCADE"] {
        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            &format!("DROP EXTENSION bundle {behavior};"),
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert!(rejected.as_catalog().extension_exists("bundle"));
        assert!(
            rejected
                .as_catalog()
                .get_index_impl(&FullName::with_schema("public", "c_id_idx"))
                .is_some()
        );
    }
    let allowed = test_helpers::apply(
        test_helpers::schema_creation_child(parent.clone()),
        "ALTER INDEX pi DEPENDS ON EXTENSION bundle; DROP EXTENSION bundle RESTRICT;",
    )?;
    assert!(allowed.problems().is_empty(), "{:?}", allowed.problems());
    assert!(
        allowed
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "pi"))
            .is_none()
    );
    assert!(
        allowed
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "c_id_idx"))
            .is_none()
    );
    let both_indexes = test_helpers::apply(
        test_helpers::schema_creation_child(parent.clone()),
        "DROP INDEX c_id_idx, pi;",
    )?;
    assert!(
        both_indexes.problems().is_empty(),
        "{:?}",
        both_indexes.problems()
    );
    assert!(
        both_indexes
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "c_id_idx"))
            .is_none()
    );
    let table_drop = test_helpers::apply(
        test_helpers::schema_creation_child(parent),
        "DROP TABLE c; DROP EXTENSION bundle;",
    )?;
    assert!(
        table_drop.problems().is_empty(),
        "{:?}",
        table_drop.problems()
    );
    assert!(
        table_drop
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "pi"))
            .is_some()
    );
    Ok(())
}

#[test]
fn extension_dependency_removal_and_failed_lookup_preserve_catalog() -> testresult::TestResult {
    use crate::sem::IndexAlteration;

    let context = test_helpers::postgres(
        "CREATE EXTENSION bundle; CREATE EXTENSION other;
         CREATE TABLE items (id integer); CREATE INDEX idx ON items(id);",
    )?;
    let id = context
        .as_catalog()
        .extension_definition("bundle")
        .unwrap()
        .id();
    let result = test_helpers::alter_index_statement(
        context,
        "ALTER INDEX idx DEPENDS ON EXTENSION bundle",
    )?;
    let statement = result.ast().as_alter_index().unwrap();
    assert!(statement.is_applicable());
    assert!(statement.target().unwrap().index_id().is_some());
    let [IndexAlteration::ExtensionDependency(change)] = statement.operations() else {
        panic!("expected extension dependency");
    };
    assert_eq!(change.extension(), Some(id));
    let result = test_helpers::alter_index_statement(
        result.into_context(),
        "ALTER INDEX idx NO DEPENDS ON EXTENSION missing",
    )?;
    assert!(!result.ast().as_alter_index().unwrap().is_applicable());
    assert_eq!(
        result.context().problems().last().unwrap().code(),
        "extension_not_found"
    );
    let context = test_helpers::apply(
        result.into_context(),
        "ALTER INDEX idx NO DEPENDS ON EXTENSION bundle;
         ALTER INDEX idx NO DEPENDS ON EXTENSION bundle;
         DROP EXTENSION bundle;",
    )?;
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "idx"))
            .is_some()
    );
    assert!(context.as_catalog().extension_exists("other"));
    Ok(())
}

#[test]
fn multiple_extensions_bind_the_selected_quoted_index() -> testresult::TestResult {
    let mut context = test_helpers::postgres(
        "CREATE EXTENSION one; CREATE EXTENSION two;
         CREATE SCHEMA first; CREATE SCHEMA second;
         CREATE TABLE first.items (id integer); CREATE TABLE second.items (id integer);
         CREATE INDEX \"Key\" ON first.items (id); CREATE INDEX \"Key\" ON second.items (id);",
    )?;
    configure_search_path(&mut context, &["first", "second"]);
    let context = test_helpers::apply(
        context,
        "ALTER INDEX \"Key\" DEPENDS ON EXTENSION one;
         ALTER INDEX \"Key\" DEPENDS ON EXTENSION two;
         ALTER INDEX \"Key\" NO DEPENDS ON EXTENSION one;
         DROP EXTENSION one;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("first", "Key"))
            .is_some()
    );
    assert!(context.as_catalog().extension_exists("two"));
    let context = test_helpers::apply(context, "DROP EXTENSION two;")?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("first", "Key"))
            .is_none()
    );
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("second", "Key"))
            .is_some()
    );
    Ok(())
}

#[test]
fn adopted_index_preserves_extension_dependency_and_constraint_ownership() -> testresult::TestResult
{
    let context = test_helpers::postgres(
        "CREATE EXTENSION bundle; CREATE TABLE items (id integer);
         CREATE UNIQUE INDEX original ON items (id);
         ALTER INDEX original DEPENDS ON EXTENSION bundle;
         ALTER TABLE items ADD CONSTRAINT adopted UNIQUE USING INDEX original;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    let parent = context.freeze();
    let rejected = test_helpers::apply(
        test_helpers::schema_creation_child(parent.clone()),
        "DROP EXTENSION bundle RESTRICT;",
    )?;
    assert_eq!(rejected.problems().len(), 1);
    assert!(rejected.as_catalog().extension_exists("bundle"));
    assert!(
        rejected
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "adopted"))
            .is_some()
    );
    let cascade = test_helpers::apply(
        test_helpers::schema_creation_child(parent),
        "DROP EXTENSION bundle CASCADE;",
    )?;
    assert!(cascade.problems().is_empty(), "{:?}", cascade.problems());
    assert!(
        cascade
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "adopted"))
            .is_none()
    );
    Ok(())
}

#[test]
fn new_partition_index_does_not_inherit_extension_dependency() -> testresult::TestResult {
    let context = test_helpers::postgres(
        "CREATE EXTENSION bundle;
         CREATE TABLE p (id integer) PARTITION BY RANGE (id);
         CREATE INDEX pi ON p(id);
         ALTER INDEX pi DEPENDS ON EXTENSION bundle;
         CREATE TABLE c (id integer);
         ALTER TABLE p ATTACH PARTITION c FOR VALUES FROM (0) TO (10);
         ALTER INDEX pi NO DEPENDS ON EXTENSION bundle;
         DROP EXTENSION bundle;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "pi"))
            .is_some()
    );
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "c_id_idx"))
            .is_some()
    );
    Ok(())
}

#[test]
fn missing_extension_stays_inapplicable_when_diagnostic_is_suppressed() -> testresult::TestResult {
    use crate::{ast::StatementNode, sem::RelationAlteration};

    let mut context = test_helpers::alter_index_seed(
        "CREATE TABLE items (id integer); CREATE INDEX idx ON items (id);",
    )?;
    let StatementNode::AlterRelation(relation) =
        test_helpers::ownership_statement("ALTER INDEX idx DEPENDS ON EXTENSION absent")?
    else {
        panic!("expected ALTER INDEX");
    };
    context.begin_parameter_type_analysis();
    let result = RelationAlteration::analyze_non_table(
        &relation,
        &mut context,
        Some(&test_helpers::source_span()),
    );
    let diagnostics = context.analysis_state_mut().take_problems();
    let statement = context.finish_analysis(result)?;
    assert_eq!(diagnostics.len(), 1);
    assert!(!statement.as_alter_index().unwrap().is_applicable());
    let context = statement.apply_relation_alter(context)?;
    assert!(context.problems().is_empty());
    assert!(
        context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "idx"))
            .is_some()
    );
    Ok(())
}
