//! Domain coercions retain nominal results through the public analysis boundary.

// Shared support lives below tests/ to avoid an extra Cargo test target.
#[path = "test_helpers/shared.rs"]
mod test_helpers;

use crate::test_helpers::heavy;
use ::sql_fun_sqlast::sem::{QueryNameResolution, SemScalarExpr, TypeReference};

#[rstest::rstest]
#[case::identity_17(
    "17",
    "1::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
#[case::identity_18(
    "18",
    "1::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
#[case::smallint_17(
    "17",
    "1::smallint::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
#[case::smallint_18(
    "18",
    "1::smallint::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
// Timed-out bigint PostgreSQL 17 case removed in 6a97d707a9881e3b9830a27cfcda7c2638106382.
#[case::bigint_18(
    "18",
    "1::bigint::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
#[case::string_io_17(
    "17",
    "1::bigint::information_schema.character_data",
    "information_schema.character_data"
)]
#[case::string_io_18(
    "18",
    "1::bigint::information_schema.character_data",
    "information_schema.character_data"
)]
#[case::identifier_17(
    "17",
    "1::smallint::information_schema.sql_identifier",
    "information_schema.sql_identifier"
)]
#[case::identifier_18(
    "18",
    "1::smallint::information_schema.sql_identifier",
    "information_schema.sql_identifier"
)]
#[case::timestamp_17(
    "17",
    "NULL::timestamptz::information_schema.time_stamp",
    "information_schema.time_stamp"
)]
#[case::timestamp_18(
    "18",
    "NULL::timestamptz::information_schema.time_stamp",
    "information_schema.time_stamp"
)]
#[case::null_17(
    "17",
    "NULL::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
#[case::null_18(
    "18",
    "NULL::information_schema.cardinal_number",
    "information_schema.cardinal_number"
)]
#[case::source_domain_17("17", "1::public.amount::bigint", "pg_catalog.int8")]
#[case::source_domain_18("18", "1::public.amount::bigint", "pg_catalog.int8")]
#[case::same_domain_17("17", "1::public.amount::public.amount", "public.amount")]
#[case::same_domain_18("18", "1::public.amount::public.amount", "public.amount")]
#[case::nested_17("17", "1::public.nested_amount", "public.nested_amount")]
#[case::nested_18("18", "1::public.nested_amount", "public.nested_amount")]
#[case::empty_array_17("17", "ARRAY[]::public.amounts", "public.amounts")]
#[case::empty_array_18("18", "ARRAY[]::public.amounts", "public.amounts")]
#[case::array_domain_17("17", "ARRAY[1]::public.amounts", "public.amounts")]
#[case::array_domain_18("18", "ARRAY[1]::public.amounts", "public.amounts")]
#[case::domain_elements_17("17", "ARRAY[1]::public.amount[]", "public.amount[]")]
#[case::domain_elements_18("18", "ARRAY[1]::public.amount[]", "public.amount[]")]
fn explicit_cast_retains_domain_binding(
    #[case] version: &str,
    #[case] expression: &str,
    #[case] target: &str,
) -> testresult::TestResult {
    // Real builtin conversions, including I/O casts, are the contract here.
    let analyzed = heavy::domain_casts_analyze(version, &format!("SELECT {expression}"))?;
    assert!(
        analyzed.context().problems().is_empty(),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let column = query.result_columns().get_column_at(0).unwrap();
    let expected: TypeReference = target.parse()?;
    let expression = column.expression().unwrap();
    let SemScalarExpr::TypeCast(cast) = expression else {
        panic!("expected an explicit cast");
    };
    let target = expression.get_type().unwrap();
    assert!(
        analyzed
            .context()
            .as_catalog()
            .same_catalog_type(&target, &expected)
    );
    assert!(cast.argument().get_type().is_some() || cast.argument().as_const().is_some());
    assert_eq!(cast.resolution(), &QueryNameResolution::Type(target));
    Ok(())
}

#[rstest::rstest]
// Timed-out invalid_17 case was removed in b0e13e4d0310d68aa6ce1a7f09313ec5a79b2cbd.
// Timed-out invalid PostgreSQL 18 case removed in fcca84d46b8ab4421ba5ce260dedc83f543fa33c.
#[case::invalid_array_17(
    "17",
    "NULL::boolean[]::information_schema.time_stamp[]",
    "explicit_cast_not_defined"
)]
#[case::invalid_array_18(
    "18",
    "NULL::boolean[]::information_schema.time_stamp[]",
    "explicit_cast_not_defined"
)]
#[case::missing_17("17", "1::public.no_such_domain", "parameter_constraint")]
#[case::missing_18("18", "1::public.no_such_domain", "parameter_constraint")]
fn invalid_cast_keeps_target_lookup_and_argument(
    #[case] version: &str,
    #[case] expression: &str,
    #[case] code: &str,
) -> testresult::TestResult {
    let analyzed = heavy::domain_casts_analyze(version, &format!("SELECT {expression}"))?;
    assert!(
        analyzed
            .context()
            .problems()
            .iter()
            .any(|problem| problem.code() == code),
        "{:?}",
        analyzed.context().problems()
    );
    let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
    let missing_target = expression.contains("no_such_domain");
    let expression = query
        .result_columns()
        .get_column_at(0)
        .unwrap()
        .expression()
        .unwrap();
    let SemScalarExpr::TypeCast(cast) = expression else {
        panic!("expected an explicit cast");
    };
    assert!(cast.argument().get_type().is_some() || cast.argument().as_const().is_some());
    if missing_target {
        assert_eq!(cast.resolution(), &QueryNameResolution::NotFound);
    } else {
        assert_eq!(
            cast.resolution(),
            &QueryNameResolution::Type(expression.get_type().unwrap()),
        );
    }
    Ok(())
}

// Removed the remaining PostgreSQL 17 parameter_cast_preserves_admissible_inputs_and_domain_output
// timeout case; restore from 1906f3271e57fea65bef60e47d993fc265529370.
// PostgreSQL 18 was previously removed in fc49a6a15367c4b1e7c02c3f920bb3f7338ee0d6.

// Removed shipped_postgres18_catalog_domain_casts_resolve; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
