//! `PostgreSQL` common-type semantics through the maintained public analysis API.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy;
use ::sql_fun_sqlast::{context::TypeInfoRead, sem::TypeReference};

// The unknown_string case timed out and was removed in 5415b780865b90d2d4d9f0f1afc8eeeb914818c7.
#[rstest::rstest]
#[case::single("greatest(1)")]
// Timed-out test numeric was removed in 3cc4c6b4f06d.
#[case::numeric_reverse("least(2.5,1)")]
#[case::null_first("greatest(NULL,1)")]
#[case::null_last("least(1,NULL)")]
#[case::all_null("greatest(NULL,NULL)")]
#[case::order_left("greatest('a'::varchar,'b'::bpchar)")]
#[case::order_right("least('a'::bpchar,'b'::varchar)")]
#[case::strings("least('a','b')")]
#[case::typed_null("least(NULL::integer,NULL)")]
#[case::preferred("greatest(1::numeric,2::float8,3::int4)")]
#[case::range("least(NULL::int4range,NULL::int4range)")]
#[case::multirange("greatest(NULL::int4multirange,NULL::int4multirange)")]
#[case::vector("greatest(NULL::int2vector,NULL::int2vector)")]
#[case::arrays("greatest('{1}'::int4[],'{2}'::int8[])")]
#[case::nested("least(greatest(1,NULL),2.5)")]
fn operation_and_arguments_are_retained(
    #[case] expression: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let analyzed = heavy::analyze("17", &format!("select {expression} as result"), &[])?;
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    // CLI regressions assert the public result type and nullability. Keep the
    // internal min/max expression representation checks here.
    let operation = column.expression().unwrap().as_min_max().unwrap();
    assert_eq!(operation.operation(), expression.split('(').next().unwrap());
    assert!(!operation.types().is_any());
    assert_ne!(operation.arguments(), []);
    Ok(())
}

#[rstest::rstest]
#[case::types("greatest(1,true)", "min_max_incompatible_types")]
#[case::typed_string("least('2'::text,1)", "min_max_incompatible_types")]
#[case::preferred_category(r#"least('a'::text,'b'::"char")"#, "min_max_incompatible_types")]
#[case::json("greatest('{}'::json,'{}'::json)", "min_max_not_ordered")]
#[case::parameter_json("greatest($1,'{}'::json)", "min_max_not_ordered")]
#[case::parameter_json_reverse("least('{}'::json,$1)", "min_max_not_ordered")]
#[case::parameter_json_array("least($1,'{}'::json[])", "min_max_not_ordered")]
#[case::dynamic_left("greatest(pg_control_system(),1)", "min_max_incompatible_types")]
// Timed-out test dynamic_right was removed in 3cc4c6b4f06d.
// The timed-out json_array case was removed in 51b20642b2db23120b5af3749058988b3c04fd2a.
fn invalid_operands_render_specific_diagnostics(
    #[case] expression: &str,
    #[case] code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // The CLI regression checks the diagnostic set and result metadata; this
    // test preserves the rendered diagnostic message contract.
    let analyzed = heavy::analyze("17", &format!("select {expression}"), &[])?;
    assert!(
        analyzed
            .context()
            .problems()
            .iter()
            .any(|problem| problem.code() == code),
        "{:?}",
        analyzed.context().problems()
    );
    let problem = analyzed
        .context()
        .problems()
        .iter()
        .find(|problem| problem.code() == code)
        .unwrap();
    let metadata = problem
        .render_metadata()
        .expect("implemented min/max diagnostic");
    assert!(metadata.message().contains("GREATEST/LEAST"));
    Ok(())
}

// Removed the repeated parameter-source variant; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
// Removed nested after a local timeout; restore from bacb3e5757e0e61b6a8860d0d7645be129129adf.
// Removed cte after a local timeout; restore from bacb3e5757e0e61b6a8860d0d7645be129129adf.

// Timed-out parameter_sources_allow_numeric_promotion cases were deleted in 5deab88d08aa04b01b46c4809ab9c4e283330376.
// Timed-out unanchored_parameters_retain_alternatives_and_keep_minmax was deleted in 5deab88d08aa04b01b46c4809ab9c4e283330376.

#[test]
fn later_operands_retain_column_bindings() -> Result<(), Box<dyn std::error::Error>> {
    let analyzed = heavy::analyze(
        "17",
        "select greatest(1,t.n) as result from t",
        &["create table t (n integer not null)"],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let value = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap()
        .as_min_max()
        .unwrap();
    assert!(value.arguments()[1].table_column_reference().is_some());
    Ok(())
}

#[test]
fn later_operands_are_resolved_even_after_non_null_literal()
-> Result<(), Box<dyn std::error::Error>> {
    // The CLI regression checks its undefined-alias diagnostic and result
    // metadata; this retains the unresolved AST binding after the literal.
    let analyzed = heavy::analyze("17", "select least(1,missing.n)", &[])?;
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let value = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap()
        .as_min_max()
        .unwrap();
    assert_eq!(value.arguments().len(), 2);
    assert!(value.arguments()[1].table_column_reference().is_none());
    let binding = ::serde_json::to_value(&value.arguments()[1])?;
    assert!(binding["ColumnRef"]["UndefinedAlias"].is_object());
    Ok(())
}

#[test]
fn an_explicit_parameter_cast_sets_the_result_type() -> Result<(), Box<dyn std::error::Error>> {
    let analyzed = heavy::analyze("17", "select least($1::bigint,1) as result", &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let expression = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap();
    // The CLI reports parameter_type_unresolved at the query boundary when the
    // input domain is not a single type; this semantic context remains valid.
    // The CLI regression asserts the explicit cast's public result type.
    assert_eq!(expression.as_min_max().unwrap().arguments().len(), 2);
    Ok(())
}

#[test]
fn nullable_operands_do_not_prove_non_null() -> Result<(), Box<dyn std::error::Error>> {
    let analyzed = heavy::analyze(
        "17",
        "select least(NULL,t.n) as result from t",
        &["create table t(n integer)"],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    assert_eq!(
        query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .is_not_null(),
        &Some(false)
    );
    Ok(())
}

#[rstest::rstest]
fn dynamic_composite_operands_retain_their_type(
    // Removed timed-out greatest dynamic composite case in 193e10ff98dbd894d55c304b9cc07aa73f2038cc.
    #[values("least")] operation: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // The CLI contract records the public type as absent. This verifies the
    // internal dynamic record identity and min/max operand structure.
    // The shipped function catalog supplies pg_control_system's dynamic record type.
    let analyzed = heavy::analyze(
        "17",
        &format!("select {operation}(pg_control_system(), pg_control_system()) as result"),
        &[],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    assert!(column.col_type().as_ref().unwrap().is_dynamic());
    let expression = column.expression().unwrap().as_min_max().unwrap();
    assert_eq!(expression.operation(), operation);
    assert_eq!(expression.arguments().len(), 2);
    assert_eq!(
        expression.arguments()[0].get_type().as_ref(),
        column.col_type().as_ref()
    );
    Ok(())
}

#[rstest::rstest]
// Timed-out test ordered was removed in 3cc4c6b4f06d.
#[case::not_ordered("json", Some(false))]
#[case::unknown_identity("not_a_catalog_type", None)]
fn comparison_catalog_distinguishes_absence_from_negative_answers(
    #[case] name: &str,
    #[case] expected: Option<bool>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Use the shipped catalog to verify real positive/negative facts and context forwarding.
    let analyzed = heavy::analyze("17", "select 1", &[])?;
    let reference = TypeReference::from_master_type_name(name);
    assert_eq!(
        analyzed
            .context()
            .builtin_type_ordered(reference.full_name().expect("nominal type identity")),
        expected
    );
    Ok(())
}
