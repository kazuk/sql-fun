//! Replica identity contracts through the schema analysis and application path.

use crate::{
    context::{BaseParseContext, ParseContext},
    names::FullName,
    sem::{ReplicaIdentity, ReplicaIdentityOutcome, problem::ReplicaIdentityProblem},
    test_helpers::column_attributes as catalog,
};

#[test]
fn replica_identity_replaces_and_clears_the_selected_index() -> testresult::TestResult {
    let mut context = catalog::seed(
        "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY, payload integer)",
        "17",
    )?;
    for sql in [
        "CREATE UNIQUE INDEX t_other ON t (id) INCLUDE (payload)",
        "ALTER TABLE t REPLICA IDENTITY USING INDEX t_key",
    ] {
        context = catalog::apply(context, sql)?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }
    let name = catalog::table_name();
    assert_eq!(
        context.get_table(&name).unwrap().replica_identity(),
        &ReplicaIdentity::using_index(Some(&FullName::with_schema("public", "t_key"))),
    );

    for (sql, expected) in [
        (
            "ALTER TABLE t REPLICA IDENTITY USING INDEX t_other",
            ReplicaIdentity::using_index(Some(&FullName::with_schema("public", "t_other"))),
        ),
        (
            "ALTER TABLE t REPLICA IDENTITY NOTHING, REPLICA IDENTITY FULL",
            ReplicaIdentity::full(),
        ),
        (
            "ALTER TABLE t REPLICA IDENTITY NOTHING",
            ReplicaIdentity::nothing(),
        ),
        (
            "ALTER TABLE t REPLICA IDENTITY DEFAULT",
            ReplicaIdentity::default(),
        ),
    ] {
        context = catalog::apply(context, sql)?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(
            context.get_table(&name).unwrap().replica_identity(),
            &expected
        );
    }
    Ok(())
}

#[test]
fn rejected_action_preserves_identity_for_subsequent_analysis() -> testresult::TestResult {
    let context = catalog::seed("CREATE TABLE t (id integer)", "17")?;
    let context =
        catalog::apply(context, "CREATE UNIQUE INDEX nullable_key ON t (id)")?.into_context();
    let rejected = catalog::apply(
        context,
        "ALTER TABLE t REPLICA IDENTITY FULL, REPLICA IDENTITY USING INDEX nullable_key",
    )?;
    let statement = rejected.ast().alter_table_statement().unwrap();
    assert!(!statement.can_apply());
    let change = statement.commands()[1].replica_identity_change().unwrap();
    assert_eq!(
        change.resolved_index(),
        Some(&FullName::with_schema("public", "nullable_key")),
    );
    assert_eq!(
        change.outcome(),
        ReplicaIdentityOutcome::rejected(ReplicaIdentityProblem::nullable_key()),
    );
    assert_eq!(rejected.context().problems().len(), 1);
    let next = catalog::apply(rejected.into_context(), "SELECT id FROM t")?;
    assert!(next.ast().select_statement().is_some());
    let table = next.context().get_table(&catalog::table_name()).unwrap();
    assert_eq!(table.replica_identity(), &ReplicaIdentity::default());
    assert!(table.alter_statements().is_empty());
    Ok(())
}

#[test]
fn dropping_a_selected_constraint_index_clears_only_the_child_layer() -> testresult::TestResult {
    let context = catalog::seed(
        "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY)",
        "17",
    )?;
    let context =
        catalog::apply(context, "ALTER TABLE t REPLICA IDENTITY USING INDEX t_key")?.into_context();
    let parent = context.freeze();
    let result = catalog::apply(
        catalog::child(parent.clone()),
        "ALTER TABLE t DROP CONSTRAINT t_key",
    )?;
    assert!(result.context().problems().is_empty());
    let name = catalog::table_name();
    let table = result.context().get_table(&name).unwrap();
    assert_eq!(
        table.replica_identity(),
        &ReplicaIdentity::using_index(None)
    );
    assert_eq!(
        parent.get_table(&name).unwrap().replica_identity(),
        &ReplicaIdentity::using_index(Some(&FullName::with_schema("public", "t_key"))),
    );
    Ok(())
}

#[test]
fn table_rename_preserves_the_selected_index() -> testresult::TestResult {
    use crate::names::TableName;

    let context = catalog::seed("CREATE TABLE t (id integer NOT NULL)", "17")?;
    let context =
        catalog::apply(context, "CREATE UNIQUE INDEX \"IdentityKey\" ON t ((id))")?.into_context();
    let context = catalog::apply(
        context,
        "ALTER TABLE t REPLICA IDENTITY USING INDEX \"IdentityKey\"",
    )?
    .into_context();
    let result = catalog::apply(context, "ALTER TABLE t RENAME TO renamed")?;
    assert!(
        result.context().problems().is_empty(),
        "{:?}",
        result.context().problems()
    );
    let renamed = TableName::from(FullName::with_schema("public", "renamed"));
    assert_eq!(
        result
            .context()
            .get_table(&renamed)
            .unwrap()
            .replica_identity(),
        &ReplicaIdentity::using_index(Some(&FullName::with_schema("public", "IdentityKey"))),
    );
    Ok(())
}

#[test]
fn selected_key_stays_not_null_after_a_rejected_alter() -> testresult::TestResult {
    let mut context = catalog::seed(
        "CREATE TABLE t (id integer NOT NULL, payload integer NOT NULL)",
        "17",
    )?;
    for sql in [
        "CREATE UNIQUE INDEX selected ON t (id) INCLUDE (payload)",
        "ALTER TABLE t REPLICA IDENTITY USING INDEX selected",
        "ALTER TABLE t ALTER COLUMN payload DROP NOT NULL",
    ] {
        context = catalog::apply(context, sql)?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }
    let rejected = catalog::apply(context, "ALTER TABLE t ALTER COLUMN id DROP NOT NULL")?;
    assert_eq!(
        rejected.context().problems()[0].code(),
        "alter_column_replica_identity"
    );
    assert_eq!(
        catalog::column(rejected.context(), "id").is_not_null(),
        Some(true)
    );
    assert_eq!(
        catalog::column(rejected.context(), "payload").is_not_null(),
        Some(false)
    );
    Ok(())
}
