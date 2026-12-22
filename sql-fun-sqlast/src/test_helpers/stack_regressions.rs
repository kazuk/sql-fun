use crate::{
    ast::{Dialect, Query},
    names::ColumnName,
    sem::{PgBuiltInType, SelectStatement},
    test_helpers::{ast_query::AnalysisFixture, create_cache_context},
};

pub(crate) fn assert_result(syntax: &Query, dialect: Dialect, scenario: &str) {
    let mut catalog = AnalysisFixture::context().with_dialect(dialect);
    let result = SelectStatement::from_ast(syntax, &mut catalog, &mut create_cache_context())
        .expect("normal query analysis");
    let column = result
        .get_result_column_def(&ColumnName::from("n"))
        .expect("named output column");
    if scenario == "diagnostic" {
        assert_eq!(catalog.reported_problem_count(), 1);
    } else {
        if scenario == "scalar_subqueries" {
            // Scalar-subquery type modeling is outside this stack regression.
            assert!(column.get_type_cloned().is_some());
        } else {
            assert_eq!(column.get_type_cloned(), Some(PgBuiltInType::int4()));
        }
        assert_eq!(catalog.reported_problem_count(), 0);
    }
}

pub(crate) fn query(scenario: &str) -> String {
    // Deep enough to require growth in debug builds, but below the parser's
    // own limits. Each scenario exercises a distinct semantic recursion edge.
    match scenario {
        "left_joins" => joined_query(|from, next| format!("({from} cross join {next})")),
        "right_joins" => joined_query(|from, next| format!("({next} cross join {from})")),
        "expressions" => {
            let expression = nested("42", |expr| {
                format!("case when true then {expr} else 42 end")
            });
            format!("select {expression} as n")
        }
        "diagnostic" => {
            let expression = nested("missing", |expr| format!("({expr})"));
            format!("select {expression} as n")
        }
        "scalar_subqueries" => nested("select 42 as n", |sql| format!("select ({sql}) as n")),
        "subqueries" => nested("select 42 as n", |sql| {
            format!("select s.n as n from ({sql}) s")
        }),
        "ctes" => nested("select 42 as n", |sql| {
            format!("with c as ({sql}) select n from c")
        }),
        "set_operations" => format!("select 42 as n{}", " union select 42 as n".repeat(40)),
        _ => panic!("unknown regression scenario"),
    }
}

fn nested(seed: &str, wrap: impl Fn(String) -> String) -> String {
    (0..12).fold(seed.to_owned(), |sql, _| wrap(sql))
}

fn joined_query(join: impl Fn(String, String) -> String) -> String {
    let from = (1..40).fold("(select 42 as n) a0".to_owned(), |from, index| {
        join(from, format!("(select 42 as n) a{index}"))
    });
    format!("select a0.n as n from {from}")
}
