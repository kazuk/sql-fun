//! `PostgreSQL` vector coercion and builtin polymorphism through SQL analysis.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy;
use ::sql_fun_sqlast::sem::{CastResolution, ColumnReferenceExpr, SemScalarExpr, TypeReference};

#[rstest::rstest]
#[case::oid_cast("'1 2'::oidvector::oid[]", "_oid")]
#[case::int2_cast("'1 2'::int2vector::smallint[]", "_int2")]
#[case::widening("'1 2'::int2vector::integer[]", "_int4")]
#[case::assignment("'1 2'::oidvector::integer[]", "_int4")]
#[case::scalar_unnest("unnest('1 2'::int2vector)", "int2")]
#[case::oid_unnest("unnest('1 2'::oidvector)", "oid")]
// The timed-out common_append case was removed in 58c72cc1be1faf82da96560690234613f5746bb9.
#[case::common_cat("array_cat('1 2'::int2vector, ARRAY[3,4]::smallint[])", "_int2")]
#[case::simple_identity("array_agg('1 2'::int2vector)", "int2vector")]
#[case::vector_array("unnest(ARRAY['1 2'::int2vector])", "int2vector")]
#[case::typed_parameter("unnest($1::int2vector)", "int2")]
fn builtin_vector_results(
    #[case] expression: &str,
    #[case] expected: &str,
) -> testresult::TestResult {
    // The shipped builtin signatures and casts are the contract under test.
    let analyzed = heavy::analyze("17", &format!("SELECT {expression} AS result"), &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    assert!(analyzed.context().as_catalog().same_catalog_type(
        column.col_type().as_ref().unwrap(),
        &TypeReference::from_master_type_name(expected)
    ));
    let expression = column.expression().unwrap();
    if let Some(function) = expression.as_function_call() {
        assert!(function.overload().is_some());
        assert!(!function.args().is_empty());
        for argument in function.args() {
            assert!(
                analyzed.context().as_catalog().same_catalog_type(
                    &argument.arg_expr().get_type().unwrap(),
                    argument
                        .arg_definition()
                        .as_ref()
                        .unwrap()
                        .get_type()
                        .unwrap()
                )
            );
        }
    } else {
        match expression {
            SemScalarExpr::TypeCast(cast) => assert!(cast.resolution().is_resolved()),
            SemScalarExpr::Constrained(_) => assert!(expression.get_type().is_some()),
            _ => panic!("expected cast or constrained call"),
        }
    }
    Ok(())
}

#[rstest::rstest]
#[case::int2("int2vector", "int2")]
#[case::oid("oidvector", "oid")]
fn vector_catalog_reads_and_conversion_contexts(
    #[case] vector: &str,
    #[case] element: &str,
) -> testresult::TestResult {
    // Verify JSON catalog loading and frozen schema-layer delegation together.
    let analyzed = heavy::analyze("17", "SELECT 1", &[])?;
    let context = analyzed.context();
    let vector = TypeReference::from_master_type_name(vector);
    let element = TypeReference::from_master_type_name(element);
    let array = element.array_type();
    assert_eq!(
        context.as_catalog().get_array_item_type(&vector),
        Some(element)
    );
    assert_eq!(
        context
            .as_catalog()
            .get_array_item_type(&vector.array_type()),
        Some(vector.clone())
    );
    assert_eq!(vector.is_array(), Some(false));
    let cast = context.get_implicit_cast(&vector, &array).unwrap();
    assert!(!cast.is_no_conversion());
    assert!(context.get_assignment_cast(&vector, &array).is_some());
    assert!(context.get_explicit_cast(&vector, &array).is_some());
    assert!(context.get_explicit_cast(&array, &vector).is_none());
    assert!(context.get_implicit_castable(&vector).contains(&array));
    assert!(context.cast_sources(&array, false).contains(&vector));
    assert!(context.cast_sources(&array, true).contains(&vector));
    let restored: TypeReference = ::serde_json::from_value(::serde_json::to_value(&vector)?)?;
    assert_eq!(restored, vector);
    assert_eq!(
        context
            .as_catalog()
            .get_array_item_type(&TypeReference::from_full_name(
                ::sql_fun_sqlast::names::FullName::with_schema("public", "int2vector")
            )),
        None
    );
    Ok(())
}

#[rstest::rstest]
#[case::widening("int2vector", "_int8", true, true)]
#[case::assignment("oidvector", "_int4", false, true)]
#[case::io_explicit("int2vector", "_text", false, false)]
fn vector_element_cast_context_is_preserved(
    #[case] source: &str,
    #[case] target: &str,
    #[case] implicit: bool,
    #[case] assignment: bool,
) -> testresult::TestResult {
    // Checks the actual builtin scalar casts from which vector conversions derive.
    let analyzed = heavy::analyze("17", "SELECT 1", &[])?;
    let context = analyzed.context();
    let source = TypeReference::from_master_type_name(source);
    let target = TypeReference::from_master_type_name(target);
    assert!(context.get_explicit_cast(&source, &target).is_some());
    assert_eq!(
        context.get_implicit_cast(&source, &target).is_some(),
        implicit
    );
    assert_eq!(
        context.get_assignment_cast(&source, &target).is_some(),
        assignment
    );
    assert_eq!(
        context
            .get_implicit_castable(&source)
            .iter()
            .any(|actual| context.as_catalog().same_catalog_type(actual, &target)),
        implicit
    );
    assert_eq!(
        context
            .cast_sources(&target, false)
            .iter()
            .any(|actual| context.as_catalog().same_catalog_type(actual, &source)),
        implicit
    );
    Ok(())
}

#[test]
fn vector_from_functions_retain_output_bindings() -> testresult::TestResult {
    let definition = "CREATE FUNCTION information_schema._pg_expandarray(anyarray, OUT x anyelement, OUT n integer) RETURNS SETOF record LANGUAGE sql AS ''";
    // Uses the exact shipped SQL declaration plus builtin unnest metadata.
    let analyzed = heavy::analyze(
        "17",
        "SELECT u.v, e.x, e.n FROM unnest('1 2'::int2vector) AS u(v), information_schema._pg_expandarray('1 2'::int2vector) AS e",
        &[definition],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    for (index, expected) in [(0, "int2"), (1, "int2"), (2, "int4")] {
        let column = query.result_columns().get_column_at(index).unwrap();
        assert!(analyzed.context().as_catalog().same_catalog_type(
            column.col_type().as_ref().unwrap(),
            &TypeReference::from_master_type_name(expected)
        ));
        let SemScalarExpr::ColumnRef(ColumnReferenceExpr::TableFuncColumn(binding)) =
            column.expression().unwrap()
        else {
            panic!("expected table-function column binding");
        };
        assert!(binding.overload().is_some());
        assert_eq!(binding.arguments().len(), 1);
    }
    Ok(())
}

#[rstest::rstest]
#[case::int2("int2vector")]
#[case::oid("oidvector")]
fn vector_operator_binding_keeps_named_inputs(#[case] vector: &str) -> testresult::TestResult {
    // The ordinary-array operator fix also consumes shared simple inference.
    let analyzed = heavy::analyze(
        "17",
        &format!("SELECT '1 2'::{vector} = '1 2'::{vector}"),
        &[],
    )?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    assert!(analyzed.context().as_catalog().same_catalog_type(
        column.col_type().as_ref().unwrap(),
        &TypeReference::from_master_type_name("bool")
    ));
    let expression = column.expression().unwrap();
    assert!(
        expression
            .operator_binding()
            .unwrap()
            .resolution()
            .is_resolved()
    );
    let (left, right) = expression.binary_operator_operands().unwrap();
    let expected = TypeReference::from_master_type_name(vector);
    for operand in [left, right] {
        assert!(
            analyzed
                .context()
                .as_catalog()
                .same_catalog_type(&operand.get_type().unwrap(), &expected)
        );
    }
    Ok(())
}
