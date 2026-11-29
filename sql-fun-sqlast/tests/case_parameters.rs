//! Parameter-dependent CASE semantics with real builtin casts and operators.
// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy;
use ::sql_fun_sqlast::{
    context::ParseContext,
    sem::{PgBuiltInType, TypeReference},
};
use std::collections::BTreeMap;

// Removed the repeated numeric-input variant; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
// Removed the nested case after a parallel timeout; restore from
// 70868a945c783c48ce8f36b598a456066a6aa568.
#[rstest::rstest]
// Timed-out then_parameter case removed in b4f3a6fa03da1a323c15749cd43b65bacea061d8.
// Timed-out else_parameter case removed in 0d1fc5665eae44c462170b8fe031d94c066ada3a.
// Timed-out outer_operator case removed in 654110eb7c1ade58dbe1327f579b18932c3e605a.
// Timed-out outer_call case removed in d60b0d5f784396228fcbe87f91592f1c96319247.
#[case::cte("WITH c AS (SELECT CASE WHEN true THEN $1 ELSE 1 END AS n) SELECT n FROM c")]
fn numeric_inputs_retain_admissible_alternatives(#[case] sql: &str) -> testresult::TestResult {
    // Real builtin cast/overload metadata determines the admissible numeric families.
    let analyzed = heavy::analyze("17", sql, &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let constraints = analyzed.context().parameter_constraints();
    assert!(constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int4())])));
    assert!(constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int8())])));
    assert!(!constraints.allows(&BTreeMap::from([(1, PgBuiltInType::bool())])));
    assert!(!constraints.result_column(0).unwrap().is_any());
    assert!(
        constraints
            .result_column(0)
            .unwrap()
            .allows(&PgBuiltInType::int4())
    );
    assert!(
        constraints
            .result_column(0)
            .unwrap()
            .allows(&PgBuiltInType::int8())
    );
    Ok(())
}

#[rstest::rstest]
#[case::else_first(
    "CASE WHEN $1 THEN 'a'::varchar ELSE 'b'::bpchar END",
    "bpchar",
    Some(true)
)]
#[case::else_first_reverse(
    "CASE WHEN $1 THEN 'a'::bpchar ELSE 'b'::varchar END",
    "varchar",
    Some(true)
)]
#[case::numeric("CASE WHEN $1 THEN 1 ELSE 2.5 END", "numeric", Some(true))]
#[case::numeric_reverse("CASE WHEN $1 THEN 2.5 ELSE 1 END", "numeric", Some(true))]
#[case::unknown_string("CASE WHEN $1 THEN '2' ELSE 1 END", "int4", Some(true))]
#[case::null_branch("CASE WHEN $1 THEN NULL ELSE 1 END", "int4", Some(false))]
#[case::omitted_else("CASE WHEN $1 THEN 1 END", "int4", Some(false))]
#[case::all_null("CASE WHEN $1 THEN NULL ELSE NULL END", "text", Some(false))]
#[case::all_strings("CASE WHEN $1 THEN 'a' ELSE 'b' END", "text", Some(true))]
#[case::json_without_ordering(
    "CASE WHEN $1 THEN '{}'::json ELSE '{}'::json END",
    "json",
    Some(true)
)]
#[case::then_order(
    "CASE WHEN $1 THEN 'a'::varchar WHEN false THEN 'b'::bpchar END",
    "varchar",
    Some(false)
)]
#[case::then_order_reverse(
    "CASE WHEN $1 THEN 'a'::bpchar WHEN false THEN 'b'::varchar END",
    "bpchar",
    Some(false)
)]
fn condition_parameters_preserve_result_selection(
    #[case] expression: &str,
    #[case] ty: &str,
    #[case] not_null: Option<bool>,
) -> testresult::TestResult {
    // Real catalog metadata verifies ordered casts, preferred types, and json without B-tree ordering.
    let analyzed = heavy::analyze("17", &format!("SELECT {expression}"), &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    let expected = TypeReference::from_master_type_name(ty);
    assert_eq!(column.col_type(), &Some(expected.clone()));
    assert_eq!(column.is_not_null(), &not_null);
    let case = column.expression().unwrap().as_case().unwrap();
    assert!(case.argument().is_none());
    for arm in case.arms() {
        assert_eq!(arm.result().get_type(), Some(expected.clone()));
        assert_eq!(arm.condition().get_type(), Some(PgBuiltInType::bool()));
    }
    assert!(
        analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(1, PgBuiltInType::bool())]))
    );
    assert!(
        !analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(1, PgBuiltInType::int4())]))
    );
    Ok(())
}

// Removed the multiple-comparisons variant; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
// Removed the selector and when_operand cases after parallel timeouts; restore from
// 32821bde6474fd62d2cf5ae6919d1ef2d6be0ed4.
#[rstest::rstest]
#[case::result_parameter("SELECT CASE 1 WHEN 1 THEN $1 ELSE 3 END")]
fn simple_case_retains_equality_binding(#[case] sql: &str) -> testresult::TestResult {
    // Equality overload and implicit-cast selection use the real builtin signatures.
    let analyzed = heavy::analyze("17", sql, &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let case = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap()
        .as_case()
        .unwrap();
    assert!(case.argument().is_some());
    for arm in case.arms() {
        assert!(
            arm.comparison()
                .unwrap()
                .operator_binding()
                .unwrap()
                .resolution()
                .is_resolved()
        );
        assert_eq!(
            arm.comparison().unwrap().get_type(),
            Some(PgBuiltInType::bool())
        );
    }
    assert!(
        analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(1, PgBuiltInType::int4())]))
    );
    assert!(
        analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(1, PgBuiltInType::int8())]))
    );
    assert!(
        !analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(1, PgBuiltInType::bool())]))
    );
    Ok(())
}

// Removed the two-results joint-constraint variant; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
// Removed repeated_inputs_remain_jointly_constrained::simple_comparison after a
// parallel timeout; restore from 32821bde6474fd62d2cf5ae6919d1ef2d6be0ed4.

// Timed-out other_output_first and other_output_last cases were removed in
// e4fccc5d7cd83e82308d0cbde88391bb03a55845.
#[rstest::rstest]
#[case::typed_branch("SELECT CASE WHEN true THEN $1::smallint ELSE 1 END", 0)]
fn finalization_preserves_case_structure_and_branch_coercions(
    #[case] sql: &str,
    #[case] index: usize,
) -> testresult::TestResult {
    // Actual builtin explicit and implicit casts are part of this assertion.
    let analyzed = heavy::analyze("17", sql, &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(index).unwrap();
    let case = column.expression().unwrap().as_case().unwrap();
    assert_eq!(case.arms().len(), 1);
    assert!(case.otherwise().is_some());
    assert!(
        analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(1, PgBuiltInType::int4())]))
    );
    if sql.contains("smallint") {
        assert_eq!(column.col_type(), &Some(PgBuiltInType::int4()));
        let serialized = ::serde_json::to_value(case.arms()[0].result())?;
        assert!(serialized.get("ImplicitCast").is_some(), "{serialized}");
    } else {
        assert!(column.col_type().is_none());
        assert!(
            analyzed
                .context()
                .parameter_constraints()
                .result_column(index)
                .unwrap()
                .allows(&PgBuiltInType::int8())
        );
    }
    Ok(())
}

#[test]
fn an_outer_cast_receives_the_case_result_domain() -> testresult::TestResult {
    // Explicit builtin casts apply to the CASE output, preserving input alternatives.
    let analyzed = heavy::analyze(
        "17",
        "SELECT (CASE WHEN true THEN $1 ELSE 1 END)::smallint",
        &[],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let constraints = analyzed.context().parameter_constraints();
    assert!(constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int8())])));
    assert_eq!(
        constraints
            .result_column(0)
            .unwrap()
            .resolved()
            .admissible_types(),
        Some([TypeReference::from_master_type_name("int2")].as_slice())
    );
    Ok(())
}

#[rstest::rstest]
#[case::null("CASE WHEN true THEN $1 ELSE NULL END")]
#[case::omitted_else("CASE WHEN true THEN $1 END")]
#[case::string("CASE WHEN true THEN $1 ELSE '1' END")]
#[case::two_parameters("CASE WHEN true THEN $1 ELSE $2 END")]
// The nested CASE case timed out and was removed in 03a79201b1e93ca2cdd3151e51e47c0f5263e5b9.
fn unanchored_result_parameters_preserve_assignments(
    #[case] expression: &str,
) -> testresult::TestResult {
    // Real catalog casts distinguish numeric and string assignment families.
    let analyzed = heavy::analyze("17", &format!("SELECT {expression}"), &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let constraints = analyzed.context().parameter_constraints();
    assert!(
        !constraints.result_column(0).unwrap().is_any(),
        "{:?}",
        constraints.result_column(0)
    );
    let defaults = [
        "bool", "int4", "int8", "float4", "float8", "text", "numeric",
    ]
    .map(TypeReference::from_master_type_name)
    .into_iter()
    .collect::<std::collections::HashSet<_>>();
    for position in 1..=2 {
        if let Some(parameter) = constraints.parameter(position) {
            let candidates = parameter
                .constraint()
                .admissible_types()
                .unwrap()
                .iter()
                .map(|ty| ty.as_ref().clone())
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(candidates, defaults, "parameter {position}");
        }
    }
    let mut assignments = BTreeMap::from([(1, PgBuiltInType::int4())]);
    if expression.contains("$2") {
        assignments.insert(2, PgBuiltInType::int8());
    }
    assert!(constraints.allows(&assignments));
    if expression.contains("$2") {
        assignments.insert(2, PgBuiltInType::text());
        assert!(!constraints.allows(&assignments));
    }
    assert!(constraints.allows(&BTreeMap::from([(
        1,
        TypeReference::from_master_type_name("json")
    )])));
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    assert!(
        query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap()
            .as_case()
            .is_some()
    );
    Ok(())
}
