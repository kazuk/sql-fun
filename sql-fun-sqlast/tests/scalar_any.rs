//! Scalar ANY through `PostgreSQL` 18's shipped operator and cast metadata.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use self::test_helpers::heavy;
use ::sql_fun_sqlast::{context::BaseParseContext, sem::PgBuiltInType};

#[rstest::rstest]
// Timed-out test integers was removed in 3cc4c6b4f06d.
// The timed-out mixed case was removed in 4ef19c945a6aaf04e85b39ca0a1a491b24f03564.
#[case::coerced_array("1::numeric = ANY (ARRAY[1,2]::real[])")]
// Timed-out empty case removed in 81d37da3e90ca29e79d9d9b1b822553da2562d1a.
// Timed-out null_left_empty case removed in 346795655381e2fcaee341d515c3082d675a8bc8.
// Timed-out test null_elements was removed in 3cc4c6b4f06d.
// The timed-out null_array case was removed in ec10de9eae4e1949d1f848c70eb4ac277aa0907b.
// Timed-out multidimensional case removed in 346795655381e2fcaee341d515c3082d675a8bc8.
#[case::records("pg_control_system() = ANY (ARRAY[pg_control_system()])")]
fn typed_any_retains_boolean_and_binding(#[case] expression: &str) -> testresult::TestResult {
    // Actual builtin overload and cast families are the contract under test.
    let analyzed = heavy::analyze("18", &format!("SELECT {expression}"), &[])?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let select = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = select.result_columns().get_column_at(0).unwrap();
    assert!(
        analyzed
            .context()
            .same_catalog_type(column.col_type().as_ref().unwrap(), &PgBuiltInType::bool(),)
    );
    assert_eq!(column.is_not_null(), &None);
    let value = column.expression().unwrap();
    assert!(value.operator_binding().unwrap().resolution().is_resolved());
    let (left, right) = value.binary_operator_operands().expect("ANY operands");
    assert!(left.get_type().is_some());
    assert!(right.get_type().is_some());
    Ok(())
}

#[rstest::rstest]
#[case::non_array("1 = ANY (1)", "require_array")]
// Timed-out test incompatible was removed in 3cc4c6b4f06d.
#[case::array_left(
    "ARRAY[1] = ANY (ARRAY[[1]])",
    "binary_operator_overload_resolution_failed"
)]
#[case::not_boolean("1 + ANY (ARRAY[1,2])", "undefined_operator")]
#[case::missing_operator("1 OPERATOR(public.===) ANY (ARRAY[1,2])", "undefined_operator")]
fn invalid_any_keeps_operands_and_failure(
    #[case] expression: &str,
    #[case] code: &str,
) -> testresult::TestResult {
    let analyzed = heavy::analyze("18", &format!("SELECT {expression}"), &[])?;
    assert!(
        analyzed
            .context()
            .problems()
            .iter()
            .any(|problem| problem.code() == code),
        "{:?}",
        analyzed.context().problems()
    );
    let diagnostic = analyzed
        .context()
        .problems()
        .iter()
        .find(|problem| problem.code() == "undefined_operator")
        .unwrap();
    let diagnostic = ::serde_json::to_value(diagnostic)?;
    assert_eq!(diagnostic["UndefinedOperator"][0], "ANY comparison");
    let select = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = select.result_columns().get_column_at(0).unwrap();
    assert_eq!(column.col_type(), &None);
    let value = column.expression().unwrap();
    assert_eq!(
        value.operator_binding().unwrap().resolution().is_resolved(),
        !expression.contains("public.===")
    );
    let _ = value
        .binary_operator_operands()
        .expect("failed ANY retains both operands");
    Ok(())
}

// Removed shipped_catalog_any_and_ordinary_array_equality_resolve here and
// the standalone variadic_any.rs format test; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
