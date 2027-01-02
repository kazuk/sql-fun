//! Replica identity contracts through the schema analysis and application path.

use crate::{
    context::{IndexInfoRead, ParseContext, SearchPathWrite, TableInfoRead, ViewInfoRead},
    names::FullName,
    sem::{ReplicaIdentity, ReplicaIdentityOutcome, problem::ReplicaIdentityProblem},
    test_helpers,
};

#[rstest::rstest]
#[case::identity_first("REPLICA IDENTITY USING INDEX uk, ADD CONSTRAINT uk UNIQUE (id)")]
#[case::constraint_first("ADD CONSTRAINT uk UNIQUE (id), REPLICA IDENTITY USING INDEX uk")]
fn identity_binds_the_staged_constraint_index(#[case] actions: &str) -> testresult::TestResult {
    use crate::{ast::Dialect, sem::AlterTable, test_helpers};

    let context = test_helpers::seed("CREATE TABLE t (id integer NOT NULL)", "17")?;
    let sql = format!("ALTER TABLE t {actions}");
    let syntax = test_helpers::public_analysis_statement(&sql, Dialect::postgres());
    let analyzed = AlterTable::analyze(&syntax, context)?;
    let statement = analyzed.ast().alter_table_statement().unwrap();
    let index = FullName::with_schema("public", "uk");
    assert!(statement.commands()[0].added_constraint().is_some());
    let change = statement.commands()[1].replica_identity_change().unwrap();
    assert_eq!(change.resolved_index(), Some(&index));
    assert_eq!(change.outcome(), ReplicaIdentityOutcome::applicable());
    assert!(analyzed.context().get_index_impl(&index).is_none());

    let applied = test_helpers::column_attributes_apply(analyzed.into_context(), &sql)?;
    assert!(applied.context().get_index_impl(&index).is_some());
    let table = applied
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert_eq!(
        table.replica_identity(),
        &ReplicaIdentity::using_index(Some(&index))
    );

    let rejected = test_helpers::column_attributes_apply(
        applied.into_context(),
        "ALTER TABLE t REPLICA IDENTITY FULL, ALTER COLUMN id DROP NOT NULL",
    )?;
    assert_eq!(
        rejected.context().problems()[0].code(),
        "alter_column_replica_identity"
    );
    let table = rejected
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert_eq!(
        table.replica_identity(),
        &ReplicaIdentity::using_index(Some(&index))
    );
    Ok(())
}

#[test]
fn rejected_identity_discards_the_staged_constraint_index() -> testresult::TestResult {
    let context = test_helpers::seed("CREATE TABLE t (id integer, payload integer)", "17")?;
    let rejected = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t ADD CONSTRAINT uk UNIQUE (id), ALTER COLUMN payload SET NOT NULL, \
         REPLICA IDENTITY USING INDEX uk",
    )?;
    let statement = rejected.ast().alter_table_statement().unwrap();
    assert!(statement.validate_analysis().is_err());
    let change = statement.commands()[2].replica_identity_change().unwrap();
    assert_eq!(
        change.outcome(),
        ReplicaIdentityOutcome::rejected(ReplicaIdentityProblem::nullable_key())
    );
    let index = FullName::with_schema("public", "uk");
    assert_eq!(change.resolved_index(), Some(&index));
    assert!(rejected.context().get_index_impl(&index).is_none());
    assert_eq!(
        test_helpers::column(rejected.context(), "payload").is_not_null(),
        Some(false)
    );
    let table = rejected
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert!(table.alter_statements().is_empty());
    assert_eq!(table.replica_identity(), &ReplicaIdentity::default());
    let retry = test_helpers::column_attributes_apply(
        rejected.into_context(),
        "ALTER TABLE t ADD CONSTRAINT uk UNIQUE (id)",
    )?;
    assert!(retry.context().get_index_impl(&index).is_some());
    Ok(())
}

#[test]
fn replica_identity_replaces_and_clears_the_selected_index() -> testresult::TestResult {
    let mut context = test_helpers::seed(
        "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY, payload integer)",
        "17",
    )?;
    for sql in [
        "CREATE UNIQUE INDEX t_other ON t (id) INCLUDE (payload)",
        "ALTER TABLE t REPLICA IDENTITY USING INDEX t_key",
    ] {
        context = test_helpers::column_attributes_apply(context, sql)?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }
    let name = test_helpers::table_name();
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
        context = test_helpers::column_attributes_apply(context, sql)?.into_context();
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
    let context = test_helpers::seed("CREATE TABLE t (id integer)", "17")?;
    let context = test_helpers::column_attributes_apply(
        context,
        "CREATE UNIQUE INDEX nullable_key ON t (id)",
    )?
    .into_context();
    let rejected = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t REPLICA IDENTITY FULL, REPLICA IDENTITY USING INDEX nullable_key",
    )?;
    let statement = rejected.ast().alter_table_statement().unwrap();
    assert!(statement.validate_analysis().is_err());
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
    let next = test_helpers::column_attributes_apply(rejected.into_context(), "SELECT id FROM t")?;
    assert!(next.ast().select_statement().is_some());
    let table = next
        .context()
        .get_table(&test_helpers::table_name())
        .unwrap();
    assert_eq!(table.replica_identity(), &ReplicaIdentity::default());
    assert!(table.alter_statements().is_empty());
    Ok(())
}

#[test]
fn dropping_a_selected_constraint_index_clears_only_the_child_layer() -> testresult::TestResult {
    let context = test_helpers::seed(
        "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY)",
        "17",
    )?;
    let context = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t REPLICA IDENTITY USING INDEX t_key",
    )?
    .into_context();
    let parent = context.freeze();
    let result = test_helpers::column_attributes_apply(
        test_helpers::column_attributes_child(parent.clone()),
        "ALTER TABLE t DROP CONSTRAINT t_key",
    )?;
    assert!(result.context().problems().is_empty());
    let name = test_helpers::table_name();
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

    let context = test_helpers::seed("CREATE TABLE t (id integer NOT NULL)", "17")?;
    let context = test_helpers::column_attributes_apply(
        context,
        "CREATE UNIQUE INDEX \"IdentityKey\" ON t ((id))",
    )?
    .into_context();
    let context = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t REPLICA IDENTITY USING INDEX \"IdentityKey\"",
    )?
    .into_context();
    let result = test_helpers::column_attributes_apply(context, "ALTER TABLE t RENAME TO renamed")?;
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
    let mut context = test_helpers::seed(
        "CREATE TABLE t (id integer NOT NULL, payload integer NOT NULL)",
        "17",
    )?;
    for sql in [
        "CREATE UNIQUE INDEX selected ON t (id) INCLUDE (payload)",
        "ALTER TABLE t REPLICA IDENTITY USING INDEX selected",
        "ALTER TABLE t ALTER COLUMN payload DROP NOT NULL",
    ] {
        context = test_helpers::column_attributes_apply(context, sql)?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }
    let rejected = test_helpers::column_attributes_apply(
        context,
        "ALTER TABLE t ALTER COLUMN id DROP NOT NULL",
    )?;
    assert_eq!(
        rejected.context().problems()[0].code(),
        "alter_column_replica_identity"
    );
    assert_eq!(
        test_helpers::column(rejected.context(), "id").is_not_null(),
        Some(true)
    );
    assert_eq!(
        test_helpers::column(rejected.context(), "payload").is_not_null(),
        Some(false)
    );
    Ok(())
}

#[test]
fn materialized_view_modes_follow_the_bound_catalog_layer() -> testresult::TestResult {
    use crate::{
        names::{SchemaName, ViewName},
        sem::{Kind, SemAst},
        test_helpers,
    };

    let context = test_helpers::schema(&[
        "CREATE TABLE public.origin(id integer NOT NULL)",
        "CREATE MATERIALIZED VIEW public.summary AS SELECT id FROM public.origin",
        "CREATE MATERIALIZED VIEW other.summary AS SELECT id FROM public.origin",
    ])?;
    let public = ViewName::from_full_name(&FullName::with_schema("public", "summary"));
    let other = ViewName::from_full_name(&FullName::with_schema("other", "summary"));
    assert_eq!(
        context.get_view(&other).unwrap().replica_identity(),
        Some(&ReplicaIdentity::default())
    );
    let frozen = context.freeze();
    let mut context = test_helpers::column_attributes_child(frozen.clone());
    context.set_search_path(&[SchemaName::from("other"), SchemaName::from("public")]);
    for (sql, mode) in [
        (
            "ALTER MATERIALIZED VIEW summary REPLICA IDENTITY NOTHING",
            ReplicaIdentity::nothing(),
        ),
        (
            "ALTER TABLE summary REPLICA IDENTITY NOTHING, REPLICA IDENTITY FULL",
            ReplicaIdentity::full(),
        ),
        (
            "ALTER MATERIALIZED VIEW summary REPLICA IDENTITY DEFAULT",
            ReplicaIdentity::default(),
        ),
    ] {
        let result = test_helpers::column_attributes_apply(context, sql)?;
        let SemAst::AlterView(statement) = result.ast() else {
            panic!("expected materialized-view alteration");
        };
        assert_eq!(
            *statement.view(),
            result
                .context()
                .get_view_impl(other.full_name())
                .map(crate::catalog_objects::View::id)
        );
        let change = statement
            .commands()
            .last()
            .unwrap()
            .replica_identity_change()
            .unwrap();
        assert_eq!(
            change.resolved_relation_kind(),
            Some(Kind::materialized_view())
        );
        assert!(change.can_apply());
        assert!(result.context().problems().is_empty());
        context = result.into_context();
        assert_eq!(
            context.get_view(&other).unwrap().replica_identity(),
            Some(&mode)
        );
        assert_eq!(
            context.get_view(&public).unwrap().replica_identity(),
            Some(&ReplicaIdentity::default())
        );
        assert_eq!(
            frozen.get_view(&other).unwrap().replica_identity(),
            Some(&ReplicaIdentity::default())
        );
    }
    Ok(())
}

#[test]
fn materialized_view_index_failure_is_atomic_without_delivering_diagnostics()
-> testresult::TestResult {
    use crate::{
        ast::StatementNode,
        context::ViewInfoWrite,
        names::ViewName,
        sem::{Kind, ReplicaIdentityChange, SemAst},
        test_helpers::{ownership_statement, source_span},
    };

    let mut context = test_helpers::schema(&[
        "CREATE TABLE public.origin(id integer NOT NULL)",
        "CREATE MATERIALIZED VIEW public.summary AS SELECT id FROM public.origin",
        "CREATE UNIQUE INDEX summary_id ON public.summary (id)",
        "ALTER MATERIALIZED VIEW public.summary REPLICA IDENTITY NOTHING",
    ])?;
    let StatementNode::AlterRelation(syntax) = ownership_statement(
        "ALTER MATERIALIZED VIEW public.summary REPLICA IDENTITY FULL, REPLICA IDENTITY USING INDEX summary_id",
    )?
    else {
        panic!("expected ALTER relation syntax");
    };
    context.begin_parameter_type_analysis();
    let statement =
        ReplicaIdentityChange::analyze_relation(&syntax, &mut context, Some(&source_span()));
    let problems = context.analysis_state_mut().take_problems();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].code(), "replica_identity_invalid");
    let SemAst::AlterView(statement) = context.finish_analysis(statement)? else {
        panic!("expected retained alteration");
    };
    let change = statement.commands()[1].replica_identity_change().unwrap();
    assert_eq!(
        change.resolved_relation_kind(),
        Some(Kind::materialized_view())
    );
    assert_eq!(
        change.resolved_index(),
        Some(&FullName::with_schema("public", "summary_id"))
    );
    assert_eq!(
        change.outcome(),
        ReplicaIdentityOutcome::rejected(ReplicaIdentityProblem::nullable_key())
    );
    assert_eq!(statement.replica_identity_applicability(), Some(false));
    let context = context.apply_alter_view(&statement)?;
    assert!(context.problems().is_empty());
    let next = test_helpers::column_attributes_apply(context, "SELECT id FROM public.summary")?;
    assert!(next.ast().select_statement().is_some());
    let view = ViewName::from_full_name(&FullName::with_schema("public", "summary"));
    assert_eq!(
        next.context().get_view(&view).unwrap().replica_identity(),
        Some(&ReplicaIdentity::nothing())
    );
    Ok(())
}

#[rstest::rstest]
#[case::missing("missing_idx", ReplicaIdentityProblem::missing_index(), false)]
#[case::non_index("origin", ReplicaIdentityProblem::not_an_index(), false)]
#[case::wrong_owner("origin_idx", ReplicaIdentityProblem::wrong_index_owner(), true)]
#[case::nonunique("nonunique_idx", ReplicaIdentityProblem::nonunique_index(), true)]
#[case::expression("expression_idx", ReplicaIdentityProblem::expression_index(), true)]
#[case::partial("partial_idx", ReplicaIdentityProblem::partial_index(), true)]
fn materialized_view_retains_index_diagnostic_precedence(
    #[case] index: &str,
    #[case] expected: ReplicaIdentityProblem,
    #[case] bound: bool,
) -> testresult::TestResult {
    use crate::sem::SemAst;

    let context = test_helpers::schema(&[
        "CREATE TABLE public.origin(id integer NOT NULL)",
        "CREATE MATERIALIZED VIEW public.summary AS SELECT id FROM public.origin",
        "CREATE UNIQUE INDEX origin_idx ON public.origin (id)",
        "CREATE TABLE other.source(id integer)",
        "CREATE UNIQUE INDEX missing_idx ON other.source (id)",
        "CREATE INDEX nonunique_idx ON public.summary (id)",
        "CREATE UNIQUE INDEX expression_idx ON public.summary ((1))",
        "CREATE UNIQUE INDEX partial_idx ON public.summary (id) WHERE id IS NOT NULL",
    ])?;
    let result = test_helpers::column_attributes_apply(
        context,
        &format!("ALTER MATERIALIZED VIEW public.summary REPLICA IDENTITY USING INDEX {index}"),
    )?;
    let SemAst::AlterView(statement) = result.ast() else {
        panic!("expected retained alteration");
    };
    let change = statement.commands()[0].replica_identity_change().unwrap();
    assert_eq!(change.resolved_index().is_some(), bound);
    assert_eq!(change.outcome(), ReplicaIdentityOutcome::rejected(expected));
    assert_eq!(result.context().problems().len(), 1);
    Ok(())
}
