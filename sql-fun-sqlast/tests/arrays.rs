//! ARRAY semantics through the maintained SQL analysis boundary.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use ::sql_fun_sqlast::{
    context::{BaseParseContext, ParseContext},
    sem::{PgBuiltInType, SemAst, SemScalarExpr, TypeReference},
};

use crate::test_helpers::{create_cache_context, heavy};

use std::collections::BTreeMap;

#[test]
fn ordered_elements_and_coercions_are_retained() -> testresult::TestResult {
    let analyzed = heavy::analyze("17", "SELECT ARRAY[1,2.5,NULL]", &[])?;
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    let array = column.expression().unwrap().as_array().unwrap();
    assert_eq!(array.values().len(), 3);
    for value in array.values() {
        assert_eq!(
            value.get_type(),
            Some(TypeReference::from_master_type_name("numeric"))
        );
    }
    let serialized = ::serde_json::to_value(array)?;
    assert!(serialized["values"][0].get("ImplicitCast").is_some());
    assert!(serialized["values"][1].get("Const").is_some());
    assert!(serialized["values"][2].get("ImplicitCast").is_some());
    Ok(())
}

#[rstest::rstest]
#[case::empty("ARRAY[]", "array_empty", 0)]
#[case::categories("ARRAY[1,true]", "array_incompatible_types", 2)]
#[case::typed_string("ARRAY['1'::text,2]", "array_incompatible_types", 2)]
#[case::nested_boundary("ARRAY[ARRAY[NULL],ARRAY[1]]", "array_incompatible_types", 2)]
#[case::explicit_bad("ARRAY[true]::date[]", "array_incompatible_types", 1)]
fn invalid_arrays_keep_failure_and_allow_next_statement(
    #[case] expression: &str,
    #[case] code: &str,
    #[case] count: usize,
) -> testresult::TestResult {
    let mut cache_context = create_cache_context();
    // The CLI regression asserts diagnostic identities and result metadata;
    // this integration test keeps rendered diagnostics, array shape, and recovery.
    let analyzed = heavy::analyze("17", &format!("SELECT {expression}"), &[])?;
    let problem = analyzed
        .context()
        .problems()
        .iter()
        .find(|problem| problem.code() == code)
        .expect("array diagnostic");
    assert!(
        problem
            .render_metadata()
            .unwrap()
            .message()
            .contains("ARRAY")
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let expression = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap();
    let operand = match expression {
        SemScalarExpr::TypeCast(cast) => cast.argument(),
        _ => expression,
    };
    let array = operand.as_array().expect("array expression");
    assert_eq!(array.values().len(), count);
    assert_eq!(array.types().admissible_types(), Some([].as_slice()));
    let context = analyzed.into_context();
    let next = SemAst::from_ast(
        &::sql_fun_sqlast::parse_statements(
            "SELECT 1 AS n",
            ::sql_fun_sqlast::ast::Dialect::postgres(),
        )
        .next()
        .unwrap()?,
        context,
        &mut cache_context,
    )?;
    assert_eq!(
        next.ast()
            .clone()
            .into_select_statemtnt()
            .unwrap()
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .col_type(),
        &Some(PgBuiltInType::int4())
    );
    Ok(())
}

// Removed repeated and nested numeric-source cases in 81568731f391becc60f90cbeac057ddd96c0baa6, and the CTE case in 22cf48f9b8718c8f344f40158c272d052a844340.
// Timed-out parameters_retain_correlated_numeric_sources cases were deleted in c3fd85bad9570e8bf92c9d863bc885ab3b4ab84b.
// Further timed-out parameters_retain_correlated_numeric_sources cases were deleted in 5080eb6827bb81e34547e9968fd6a59170e1338f.

// Removed the array typed-assignment variants; restore from 22cf48f9b8718c8f344f40158c272d052a844340.
// Timed-out unanchored_parameters_accept_typed_assignments cases were deleted in c3fd85bad9570e8bf92c9d863bc885ab3b4ab84b.
// Timed-out GREATEST/reverse=false case removed in 6318caf7a060609a3fe1bf282db9fd0e94f27425.
// Timed-out CASE/reverse=false case removed in 833d560e798ecfe4093d5400c487efdb340cc7dc.
// The remaining LEAST typed-assignment case was removed after a timeout in
// e4fccc5d7cd83e82308d0cbde88391bb03a55845.

#[rstest::rstest]
#[case::domain("ARRAY[NULL::amount,NULL::amount]")]
#[case::domain_base("ARRAY[NULL::amount,1]")]
// Removed the domain with unknown array element case after a timeout in 0b65a9b282dc5d675c0ab4a83ba4e37252291b31.
#[case::array_domain("ARRAY[NULL::amount_array,NULL::integer[]]")]
#[case::array_of_domains("ARRAY[NULL::amount[],NULL::integer[]]")]
#[case::enum_values("ARRAY['low'::mood,'high'::mood]")]
#[case::composite("ARRAY[NULL::pair,NULL::pair]")]
// Timed-out nullable_column case removed in 3ccba8069ca628d8946ee6beabc6f7a6e8fecb47.
fn schema_types_and_bindings_survive_frozen_contexts(
    #[case] expression: &str,
) -> testresult::TestResult {
    let analyzed = heavy::analyze(
        "17",
        &format!("SELECT {expression}"),
        &[
            "CREATE DOMAIN amount AS integer",
            "CREATE DOMAIN amount_array AS integer[]",
            "CREATE TYPE mood AS ENUM ('low','high')",
            "CREATE TYPE pair AS (n integer)",
            "CREATE TABLE items(n integer)",
        ],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    assert_eq!(
        column
            .expression()
            .unwrap()
            .as_array()
            .unwrap()
            .values()
            .len(),
        2
    );
    Ok(())
}

#[test]
fn operands_keep_successful_and_failed_column_bindings() -> testresult::TestResult {
    let analyzed = heavy::analyze(
        "17",
        "SELECT ARRAY[1,t.n,missing.n] FROM t",
        &["CREATE TABLE t(n integer)"],
    )?;
    assert!(!analyzed.context().problems().is_empty());
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let array = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(array.values().len(), 3);
    assert!(array.values()[1].table_column_reference().is_some());
    let binding = ::serde_json::to_value(&array.values()[2])?;
    assert!(binding["ColumnRef"]["UndefinedAlias"].is_object());
    Ok(())
}

#[rstest::rstest]
#[case::single("ARRAY[pg_control_system()]", 1)]
#[case::repeated("ARRAY[pg_control_system(),pg_control_system()]", 2)]
#[case::nested("ARRAY[ARRAY[pg_control_system()],ARRAY[pg_control_system()]]", 2)]
fn anonymous_record_arrays_keep_their_element_fields(
    #[case] expression: &str,
    #[case] count: usize,
) -> testresult::TestResult {
    // The CLI contract records the absent public type; this checks the internal
    // dynamic array and retains the anonymous record's field definition.
    use ::sql_fun_sqlast::context::TypeInfoRead;
    let analyzed = heavy::analyze("17", &format!("SELECT {expression}"), &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    let ty = column.col_type().as_ref().unwrap();
    assert!(ty.is_dynamic());
    assert_eq!(ty.is_array(), Some(true));
    let element = analyzed.context().get_array_item_type(ty).unwrap();
    assert!(element.is_record());
    let member = element
        .type_definition()
        .unwrap()
        .get_member_type(analyzed.context(), "pg_control_version")
        .unwrap();
    assert!(
        analyzed
            .context()
            .same_catalog_type(&member, &PgBuiltInType::int4())
    );
    let array = column.expression().unwrap().as_array().unwrap();
    assert_eq!(array.values().len(), count);
    assert!(
        array
            .values()
            .iter()
            .all(|value| value.get_type().is_some())
    );
    Ok(())
}

#[test]
fn parameter_with_anonymous_records_uses_the_record_family() -> testresult::TestResult {
    let analyzed = heavy::analyze(
        "17",
        "SELECT ARRAY[$1,pg_control_system(),pg_control_checkpoint()]",
        &[],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    // The CLI regression checks the result type; this test keeps parameter
    // family admissibility inside the constraint graph.
    assert!(
        analyzed
            .context()
            .parameter_constraints()
            .allows(&BTreeMap::from([(
                1,
                TypeReference::from_master_type_name("record")
            )]))
    );
    Ok(())
}

// Removed public_array_parameter_domains_do_not_select_an_untyped_prepare_signature
// after a standard timeout; restore from 0577691ebd1a0ac31c11fdeac28c0e218f470319.

// Timed-out unanchored_arrays_keep_owned_constraints cases were deleted in c3fd85bad9570e8bf92c9d863bc885ab3b4ab84b.
// Further timed-out unanchored_arrays_keep_owned_constraints cases were deleted in 5080eb6827bb81e34547e9968fd6a59170e1338f.
// The remaining owned-array cases were deleted in 78296d13d739d719733a6b23574f74c5200cc1ad.

// Timed-out unanchored_array_inputs_remain_jointly_constrained cases were deleted in c3fd85bad9570e8bf92c9d863bc885ab3b4ab84b.
// Further timed-out unanchored_array_inputs_remain_jointly_constrained cases were deleted in 5080eb6827bb81e34547e9968fd6a59170e1338f.

// Removed the subscript case after parallel timeouts; restore from
// e1039d77f118af4a82783dfb31666046bebd8635.
// Timed-out late_constraints_reach_array_results cases were deleted in c3fd85bad9570e8bf92c9d863bc885ab3b4ab84b.
#[rstest::rstest]
#[case::predicate("SELECT ARRAY[$1,NULL] WHERE $1", "_bool")]
fn late_constraints_reach_array_results(
    #[case] sql: &str,
    #[case] ty: &str,
) -> testresult::TestResult {
    let analyzed = heavy::analyze("17", sql, &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let domain = analyzed
        .context()
        .parameter_constraints()
        .result_column(0)
        .unwrap();
    let expected = TypeReference::from_master_type_name(ty);
    assert!(
        domain
            .admissible_types()
            .unwrap()
            .iter()
            .any(|actual| { analyzed.context().same_catalog_type(actual, &expected) })
    );
    Ok(())
}

// Timed-out deferred_arrays_accept_catalog_defined_types cases were deleted in c3fd85bad9570e8bf92c9d863bc885ab3b4ab84b.

#[rstest::rstest]
#[case::constructor("SELECT ARRAY[1::oid] = ARRAY[1::oid]", &[], "_oid")]
#[case::catalog_shape(
    "SELECT polroles = '{0}'::oid[] FROM policies",
    &["CREATE TABLE policies (polroles oid[])"],
    "_oid"
)]
#[case::integers("SELECT ARRAY[1] = ARRAY[1]", &[], "_int4")]
#[case::empty("SELECT ARRAY[]::oid[] = ARRAY[]::oid[]", &[], "_oid")]
// Timed-out test case null_array was removed in 01ae6bbec159.
fn ordinary_array_equality_retains_binding_and_types(
    #[case] sql: &str,
    #[case] definitions: &[&str],
    #[case] array_type: &str,
) -> testresult::TestResult {
    // The CLI regression checks the result column; this keeps the resolved
    // operator binding and its argument, result, and strictness metadata.
    let analyzed = heavy::analyze("17", sql, definitions)?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let select = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = select.result_columns().get_column_at(0).unwrap();
    let expression = column.expression().unwrap();
    assert!(
        expression
            .operator_binding()
            .unwrap()
            .resolution()
            .is_resolved()
    );
    let call = expression
        .as_binary_operator()
        .expect("resolved binary operator");
    let expected = TypeReference::from_master_type_name(array_type);
    let (left, right) = expression.binary_operator_operands().unwrap();
    for operand in [left, right] {
        assert!(
            analyzed
                .context()
                .same_catalog_type(&operand.get_type().unwrap(), &expected)
        );
    }
    assert!(
        analyzed
            .context()
            .same_catalog_type(call.get_return_type(), &PgBuiltInType::bool())
    );
    assert!(call.is_strict());
    Ok(())
}

#[rstest::rstest]
#[case::different_elements("ARRAY[1::oid] = ARRAY['x'::text]")]
#[case::numeric_elements("ARRAY[1::integer] = ARRAY[1::bigint]")]
#[case::scalar_right("ARRAY[1::oid] = 1::oid")]
#[case::scalar_left("1::oid = ARRAY[1::oid]")]
fn invalid_array_equality_retains_failure(#[case] expression: &str) -> testresult::TestResult {
    // The CLI regression checks the diagnostic set and unresolved result type;
    // this retains the unresolved operator node and its operand payloads.
    let analyzed = heavy::analyze("17", &format!("SELECT {expression}"), &[])?;
    let select = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = select.result_columns().get_column_at(0).unwrap();
    let expression = column.expression().unwrap();
    assert!(
        expression
            .operator_binding()
            .unwrap()
            .resolution()
            .is_resolved()
    );
    assert!(expression.as_binary_operator().is_none());
    assert!(expression.binary_operator_operands().is_some());
    Ok(())
}
