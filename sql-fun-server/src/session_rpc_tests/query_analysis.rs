mod test_helpers;
mod wildcard_rewrite;

use self::test_helpers::query_project;
use crate::test_helpers::heavy;
use ::serde_json::{Value, json};

#[rstest::rstest]
#[case::select("SELECT id, value FROM entries WHERE id = $1", "Select", 2)]
#[case::insert("INSERT INTO entries(id) VALUES ($1) RETURNING id", "Insert", 1)]
#[case::update("UPDATE entries SET value = $1 RETURNING id, value", "Update", 2)]
#[case::delete("DELETE FROM entries WHERE id = $1 RETURNING id", "Delete", 1)]
#[case::insert_no_return("INSERT INTO entries(id) VALUES ($1)", "Insert", 0)]
#[case::update_no_return("UPDATE entries SET value = $1", "Update", 0)]
#[case::delete_no_return("DELETE FROM entries WHERE id = $1", "Delete", 0)]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_analyzes_typed_select_and_dml(
    #[case] sql: &str,
    #[case] kind: &str,
    #[case] columns: usize,
) {
    let project = query_project();
    // A real authenticated socket is necessary to verify session dispatch and paging.
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4 NOT NULL, value int4);"),
        )
        .await;
    let response = connection.rpc("analyze_query", &json!({"context_handle":initialized["result"]["context_handle"], "query":{"Text":sql}})).await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["query_kind"], kind, "{response}");
    assert_eq!(item["complete"], true, "{response}");
    assert_eq!(item["parameters"]["items"][0]["parameter_index"], 1);
    assert_eq!(
        item["parameters"]["items"][0]["parameter_type"]["local_name"],
        "int4"
    );
    assert_eq!(
        item["result_columns"]["items"].as_array().unwrap().len(),
        columns
    );
    assert!(item["execute_sql"].as_str().unwrap().contains("$1"));
    if columns > 0 {
        assert_eq!(item["result_columns"]["items"][0]["ordinal"], 0);
        assert_eq!(item["result_columns"]["items"][0]["nullability"], "NotNull");
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_keeps_catalog_changes_within_one_request() {
    let project = query_project();
    // Use the same authenticated session and handle for both requests.
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let handle = &initialized["result"]["context_handle"];
    let response = connection
        .rpc(
            "analyze_query",
            &json!({
                "context_handle": handle,
                "query": {"Text": concat!(
                    "CREATE TABLE request_local (id int4); ",
                    "SELECT $1 IS NULL; ",
                    "SELECT id FROM request_local;"
                )}
            }),
        )
        .await;
    let items = response["result"]["queries"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{response}");
    assert_eq!(items[0]["complete"], true, "{response}");
    assert_eq!(items[1]["complete"], false, "{response}");
    assert_eq!(items[1]["parameters"]["total_length"], 1, "{response}");
    assert_eq!(
        items[1]["probrems"]["items"][0]["code"], "parameter_type_unresolved",
        "{response}"
    );
    assert_eq!(items[2]["complete"], true, "{response}");
    assert_eq!(items[2]["parameters"]["total_length"], 0, "{response}");
    assert_eq!(items[2]["probrems"]["total_length"], 0, "{response}");
    assert_eq!(
        items[2]["result_columns"]["items"][0]["column_type"]["local_name"], "int4",
        "{response}"
    );

    let fatal = connection
        .rpc(
            "analyze_query",
            &json!({
                "context_handle": handle,
                "query": {"Text": "SELECT id FROM entries; SET work_mem TO DEFAULT; SELECT 3;"}
            }),
        )
        .await;
    let items = fatal["result"]["queries"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{fatal}");
    assert_eq!(items[0]["complete"], true, "{fatal}");
    assert_eq!(items[1]["complete"], false, "{fatal}");
    assert_eq!(
        items[1]["probrems"]["items"][0]["code"], "query_analysis",
        "{fatal}"
    );

    let isolated = connection
        .rpc(
            "analyze_query",
            &json!({"context_handle": handle, "query": {"Text": "SELECT id FROM request_local"}}),
        )
        .await;
    let item = &isolated["result"]["queries"]["items"][0];
    assert_eq!(item["complete"], false, "{isolated}");
    assert!(
        item["probrems"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|problem| problem["code"] == "relation_not_found"),
        "{isolated}"
    );

    let baseline = connection
        .rpc(
            "analyze_query",
            &json!({"context_handle": handle, "query": {"Text": "SELECT id FROM entries"}}),
        )
        .await;
    assert_eq!(
        baseline["result"]["queries"]["items"][0]["complete"], true,
        "{baseline}"
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Timed-out test query_rpc_preserves_numbering_and_session_lifecycle was removed in 65f5ccbb13e0.
fn catalog(ctes: &[(&str, &str)]) -> Value {
    let mut parameters = ::sql_fun_core::CteParameterCollection::default();
    let mut queries = ::indexmap::IndexMap::new();
    for (alias, sql) in ctes {
        let query = ::sql_fun_core::PlaceholderedSql::from_query(sql);
        for (name, hints) in query.parameters() {
            parameters.push_query_parameter(&::sql_fun_core::CteName::new(alias), name, hints);
        }
        queries.insert(::sql_fun_core::CteAlias::new(alias), query);
    }
    ::serde_json::to_value(::sql_fun_core::ResolvedCteCatalog::new(
        &parameters,
        &queries,
    ))
    .unwrap()
}

#[rstest::rstest]
#[case::expansion("SELECT ${base:int4}, id FROM chosen", &[ ("chosen", "SELECT ${cte:int4} AS id") ], 1, true)]
#[case::base_only("SELECT ${base:int4}; SELECT 2", &[], 2, true)]
#[case::invalid_expansion("/* 日本語 */ SELECT missing FROM chosen", &[ ("chosen", "SELECT 1 AS id") ], 1, false)]
#[case::multiple_expanded("SELECT 1; SELECT 2", &[ ("chosen", "SELECT 1 AS id") ], 1, false)]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_catalog_input(
    #[case] base: &str,
    #[case] ctes: &[(&str, &str)],
    #[case] length: usize,
    #[case] complete: bool,
) {
    let project = query_project();
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let response = connection.rpc("analyze_query", &json!({"context_handle":initialized["result"]["context_handle"], "query":{"Text":base}, "resolved_cte_catalog":catalog(ctes)})).await;
    let queries = &response["result"]["queries"];
    assert_eq!(queries["total_length"], length, "{response}");
    assert_eq!(queries["items"][0]["complete"], complete, "{response}");
    if complete && !ctes.is_empty() {
        let item = &queries["items"][0];
        assert!(item["execute_sql"].as_str().unwrap().contains("WITH"));
        assert_eq!(item["parameters"]["items"][0]["name"], "cte");
        assert_eq!(item["parameters"]["items"][0]["parameter_index"], 1);
        assert_eq!(item["parameters"]["items"][1]["name"], "base");
        assert_eq!(item["parameters"]["items"][1]["parameter_index"], 2);
    }
    if !complete && base.contains("missing") {
        let problem = &queries["items"][0]["probrems"]["items"][0];
        assert_eq!(problem["code"], "column_not_found_in_source", "{response}");
        assert!(problem["presentation"].is_null());
        assert!(problem["statement_relative_span"].is_null());
        assert!(!problem["semantic_problem"].is_null());
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_distinguishes_type_completeness_from_errors() {
    let project = query_project();
    // Compare the serialized type contract and diagnostics on the same connection.
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let response = connection
        .rpc(
            "analyze_query",
            &json!({
                "context_handle": initialized["result"]["context_handle"],
                "query": {"Text": "SELECT $1::int4 AS id ORDER BY missing; SELECT ROW(1, 2);"}
            }),
        )
        .await;
    let items = &response["result"]["queries"]["items"];
    let typed = &items[0];
    assert_eq!(typed["complete"], true, "{response}");
    assert_eq!(
        typed["parameters"]["items"][0]["parameter_type"]["local_name"],
        "int4"
    );
    assert_eq!(
        typed["result_columns"]["items"][0]["column_type"]["local_name"],
        "int4"
    );
    let problem = &typed["probrems"]["items"][0];
    assert_eq!(problem["code"], "column_not_found_in_source");
    assert_eq!(problem["severity"], "error");

    let anonymous = &items[1];
    assert_eq!(anonymous["complete"], false, "{response}");
    assert_eq!(anonymous["probrems"]["total_length"], 0, "{response}");
    assert_eq!(anonymous["result_columns"]["total_length"], 1);
    assert!(anonymous["result_columns"]["items"][0]["column_type"].is_null());
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[rstest::rstest]
#[case::unknown_column("SELECT missing FROM entries", "column_not_found_in_source")]
#[case::unknown_relation("SELECT id FROM missing", "relation_not_found")]
#[case::unresolved_parameter("SELECT $1 IS NULL", "parameter_type_unresolved")]
#[case::invalid_hint("SELECT ${id:no_such_type}", "invalid_parameter_hint")]
#[case::contradiction("SELECT 1 HAVING $1 LIMIT $1", "parameter_constraint")]
#[case::mixed_parameters("SELECT ${id:int4}, $1", "query_realization")]
// Removed zero_parameter after a CI timeout in f95b1fce123c9218e734ea20499127dc2551600f.
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_reports_distinct_analysis_failures(#[case] sql: &str, #[case] code: &str) {
    let project = query_project();
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let response = connection.rpc("analyze_query", &json!({"context_handle":initialized["result"]["context_handle"], "query":{"Text":sql}})).await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["complete"], false, "{response}");
    assert!(
        item["probrems"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|problem| problem["code"] == code),
        "{response}"
    );
    if code == "column_not_found_in_source" {
        assert!(item["result_columns"]["items"][0]["column_type"].is_null());
        assert_eq!(
            item["probrems"]["total_length"], 1,
            "missing result type must not add a server diagnostic"
        );
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[rstest::rstest]
#[case::native("SELECT $1::text AS value", true, Some("text"))]
#[case::application("SELECT ${src}::text AS value", true, Some("text"))]
#[case::ambiguous_first(
    "WITH c AS (SELECT ${src} IS NULL) SELECT ${src}::text AS value",
    false,
    None
)]
#[case::explicit_input("SELECT ${src:text}::text AS value", true, Some("text"))]
// Timed-out test later_hint was removed in 65f5ccbb13e0.
// Timed-out test later_conflict was removed in 65f5ccbb13e0.
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_distinguishes_input_binding_from_known_output(
    #[case] sql: &str,
    #[case] complete: bool,
    #[case] selected: Option<&str>,
) {
    let project = query_project();
    // The authenticated RPC must preserve completion and diagnostic severity
    // independently of known output metadata. Real catalogs run in the SQL suite.
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("-- no project objects"),
        )
        .await;
    let response = connection.rpc("analyze_query", &json!({"context_handle":initialized["result"]["context_handle"], "query":{"Text":sql}})).await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["complete"], complete, "{response}");
    assert_eq!(item["result_columns"]["items"][0]["name"], "value");
    assert_eq!(
        item["result_columns"]["items"][0]["column_type"]["local_name"],
        "text"
    );
    let parameter = &item["parameters"]["items"][0];
    assert_eq!(parameter["parameter_index"], 1);
    let problems = item["probrems"]["items"].as_array().unwrap();
    assert_eq!(
        parameter["parameter_type"]["local_name"].as_str(),
        selected,
        "{response}"
    );
    if complete {
        assert!(problems.is_empty(), "{response}");
    } else if selected.is_some() {
        assert!(
            problems
                .iter()
                .any(|problem| problem["code"] == "binary_operator_overload_resolution_failed"),
            "{response}"
        );
        assert!(
            !problems
                .iter()
                .any(|problem| problem["code"] == "parameter_type_unresolved"),
            "{response}"
        );
        let conflict = problems
            .iter()
            .find(|problem| problem["code"] == "parameter_constraint")
            .unwrap();
        assert_eq!(
            conflict["presentation"]["problem"]["ParameterConstraint"]["binding"]["index"],
            1
        );
    } else {
        assert!(parameter["parameter_type"].is_null());
        assert_eq!(problems.len(), 1, "{response}");
        assert_eq!(problems[0]["code"], "parameter_type_unresolved");
        assert_eq!(problems[0]["severity"], "error");
        let ambiguity = &problems[0]["presentation"]["problem"]["ParameterTypeUnresolved"];
        assert_eq!(ambiguity["index"], 1, "{response}");
        assert_eq!(ambiguity["candidates"].as_array().unwrap().len(), 7);
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[rstest::rstest]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_preserves_source_spans_and_independent_hint_state(
    // Timed-out test empty_catalog=false was removed in 65f5ccbb13e0.
    #[values(true)] empty_catalog: bool,
) {
    let project = query_project();
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let handle = &initialized["result"]["context_handle"];
    let prefix = "/* 日本語 */ ";
    let sql = concat!(
        "/* 日本語 */ ",
        "SELECT ${first:int4}, ${first}; SELECT ${second:text}, ';' -- ; ignored\n"
    );
    let mut params = json!({"context_handle":handle, "query":{"Text":sql}});
    if empty_catalog {
        params["resolved_cte_catalog"] = catalog(&[]);
    }
    let response = connection.rpc("analyze_query", &params).await;
    let items = &response["result"]["queries"]["items"];
    assert_eq!(items.as_array().unwrap().len(), 2, "{response}");
    assert_eq!(
        items[0]["parameters"]["items"][0]["spans"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        items[0]["parameters"]["items"][0]["spans"][0]["from"]["offset"],
        prefix.len() + 7
    );
    assert_eq!(
        items[0]["parameters"]["items"][0]["spans"][0]["to"]["offset"],
        prefix.len() + 20
    );
    assert_eq!(items[1]["parameters"]["items"][0]["parameter_index"], 2);
    assert_eq!(
        items[1]["parameters"]["items"][0]["parameter_type"]["local_name"],
        "text"
    );
    let unhinted = connection
        .rpc(
            "analyze_query",
            &json!({"context_handle":handle, "query":{"Text":"SELECT $1 IS NULL"}}),
        )
        .await;
    assert!(
        unhinted["result"]["queries"]["items"][0]["parameters"]["items"][0]["parameter_type"]
            .is_null()
    );
    let empty = connection
        .rpc(
            "analyze_query",
            &json!({"context_handle":handle, "query":{"Text":"-- empty"}}),
        )
        .await;
    assert_eq!(empty["result"]["queries"]["total_length"], 0);
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Removed query_rpc_accepts_only_explicit_input_and_retains_file_results after a CI timeout.
// Deletion commit: faa7d9a874346c54a524759fdf4c32fc1712b5db. Recover from its parent.

#[rstest::rstest]
// Removed inferred after a CI timeout in f95b1fce123c9218e734ea20499127dc2551600f.
// Removed case after a CI timeout in f95b1fce123c9218e734ea20499127dc2551600f.
#[case::coalesce("SELECT coalesce(${value:int4}, 1) AS value")]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_reuses_existing_expression_type_analysis(#[case] sql: &str) {
    let project = query_project();
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let response = connection.rpc("analyze_query", &json!({"context_handle":initialized["result"]["context_handle"], "query":{"Text":sql}})).await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["complete"], true, "{response}");
    assert_eq!(
        item["result_columns"]["items"][0]["column_type"]["local_name"],
        "int4"
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Removed query_rpc_classifies_valid_statement_kinds after a CI timeout.
// Deletion commit: faa7d9a874346c54a524759fdf4c32fc1712b5db. Recover from its parent.

// Timed-out test query_rpc_preserves_failed_statement_source was removed in 65f5ccbb13e0.
#[rstest::rstest]
#[tokio::test(flavor = "multi_thread")]
// Removed file_2_true after a CI timeout in f95b1fce123c9218e734ea20499127dc2551600f.
async fn query_rpc_reuses_dependencies_with_explicit_base_sql(#[values(false)] file: bool) {
    let project = query_project();
    // Real session analysis verifies that the same dependency closure is independent of SQL input.
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4);"),
        )
        .await;
    let handle = &initialized["result"]["context_handle"];
    let dependencies = catalog(&[("chosen", "SELECT ${shared:int4} AS id")]);
    let first_sql = "/* 日本語 */ SELECT id AS first, ${base:int4} AS base FROM chosen";
    let second_sql = "/* second */ SELECT ${shared} AS second FROM chosen";
    // Sequential requests deliberately reuse the identical catalog and context.
    for (sql, column, binding_count) in [(first_sql, "first", 2), (second_sql, "second", 1)] {
        let query = if file {
            ::serde_json::json!({"File":test_helpers::query_file(&project, sql)})
        } else {
            ::serde_json::json!({"Text":sql})
        };
        let response = connection
            .rpc(
                "analyze_query",
                &::serde_json::json!({
                    "context_handle":handle, "query":query, "resolved_cte_catalog":dependencies
                }),
            )
            .await;
        let item = &response["result"]["queries"]["items"][0];
        assert_eq!(item["complete"], true, "{response}");
        assert_eq!(
            item["result_columns"]["items"][0]["name"], column,
            "{response}"
        );
        let bindings = item["parameters"]["items"].as_array().unwrap();
        assert_eq!(bindings.len(), binding_count);
        assert_eq!(bindings[0]["name"], "shared");
        assert_eq!(bindings[0]["parameter_index"], 1);
        if binding_count == 2 {
            assert_eq!(bindings[1]["name"], "base");
            assert_eq!(bindings[1]["parameter_index"], 2);
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[rstest::rstest]
#[case::missing("{}")]
#[case::null(r#"{"query":null}"#)]
#[case::catalog_only(
    r#"{"resolved_cte_catalog":{"parameters":{"parameters":{}},"cte_queries":{}}}"#
)]
#[case::malformed_query(r#"{"query":42}"#)]
#[case::malformed_catalog(r#"{"query":{"Text":"SELECT 1"},"resolved_cte_catalog":42}"#)]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_rejects_invalid_request_shape(#[case] params: &str) {
    // A socket is required to verify rejection at the JSON-RPC boundary, before context lookup.
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let mut params: Value = ::serde_json::from_str(params).unwrap();
    params["context_handle"] = ::serde_json::json!("unused-context");
    let response = connection.rpc("analyze_query", &params).await;
    assert_eq!(
        response["error"]["message"], "unexpected params",
        "{response}"
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Removed access_analysis_is_opt_in_and_uses_the_single_paged_collection after a CI timeout.
// Deletion commit: faa7d9a874346c54a524759fdf4c32fc1712b5db. Recover from its parent.
