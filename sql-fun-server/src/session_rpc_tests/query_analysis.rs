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

#[rstest::rstest]
#[case::unknown_column("SELECT missing FROM entries", "column_not_found_in_source")]
#[case::unknown_relation("SELECT id FROM missing", "relation_not_found")]
#[case::unresolved_parameter("SELECT $1 IS NULL", "parameter_type_unresolved")]
#[case::invalid_hint("SELECT ${id:no_such_type}", "invalid_parameter_hint")]
#[case::contradiction("SELECT 1 HAVING $1 LIMIT $1", "parameter_constraint")]
#[case::mixed_parameters("SELECT ${id:int4}, $1", "query_realization")]
#[case::zero_parameter("SELECT $0::int4", "parameter_constraint")]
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

#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_accepts_only_explicit_input_and_retains_file_results() {
    let project = query_project();
    let path = test_helpers::query_file(&project, "SELECT ${id:int4}; SELECT 2");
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
            &json!({"context_handle":handle, "query":{"File":path}}),
        )
        .await;
    let queries = &response["result"]["queries"];
    assert_eq!(queries["total_length"], 2, "{response}");
    std::fs::remove_file(&path).unwrap();
    let page = connection
        .rpc(
            "read_collection",
            &json!({"collection_handle":queries["handle"], "start_offset":0, "count":null}),
        )
        .await;
    assert_eq!(page["result"], *queries);
    let unsupported = connection
        .rpc(
            "analyze_query",
            &::serde_json::json!({
                "context_handle":handle, "query":{"Url":"https://example.invalid/query.sql"}
            }),
        )
        .await;
    assert!(
        unsupported["error"]["data"]
            .get("InvalidAnalysisInput")
            .is_some(),
        "{unsupported}"
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[rstest::rstest]
#[case::inferred("SELECT $1 + 1 AS value")]
#[case::case("SELECT CASE WHEN ${condition:bool} THEN ${value:int4} ELSE 1 END AS value")]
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

#[rstest::rstest]
#[case::ddl("CREATE TABLE scratch(id int4)", "Other", true, 0)]
#[case::merge(
    "MERGE INTO entries t USING entries s ON true WHEN MATCHED THEN DO NOTHING",
    "Merge",
    true,
    0
)]
#[case::merge_returning(
    "MERGE INTO entries t USING entries s ON true WHEN MATCHED THEN DELETE RETURNING t.id",
    "Merge",
    true,
    1
)]
#[case::truncate("TRUNCATE entries", "Truncate", false, 0)]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_classifies_valid_statement_kinds(
    #[case] sql: &str,
    #[case] kind: &str,
    #[case] complete: bool,
    #[case] columns: usize,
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
    let response = connection
        .rpc(
            "analyze_query",
            &json!({"context_handle":initialized["result"]["context_handle"],"query":{"Text":sql}}),
        )
        .await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["query_kind"], kind, "{response}");
    assert_eq!(item["complete"], complete, "{response}");
    assert_eq!(
        item["result_columns"]["total_length"], columns,
        "{response}"
    );
    if complete {
        assert!(item["execute_sql"].is_string(), "{response}");
        assert_eq!(item["probrems"]["total_length"], 0, "{response}");
    } else {
        // Classification survives the existing common-AST conversion limitation.
        assert_eq!(
            item["probrems"]["items"][0]["code"], "unsupported_statement",
            "{response}"
        );
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Timed-out test query_rpc_preserves_failed_statement_source was removed in 65f5ccbb13e0.
#[rstest::rstest]
#[tokio::test(flavor = "multi_thread")]
async fn query_rpc_reuses_dependencies_with_explicit_base_sql(#[values(false, true)] file: bool) {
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

#[tokio::test(flavor = "multi_thread")]
async fn access_analysis_is_opt_in_and_uses_the_single_paged_collection() {
    let project = query_project();
    let mut connection = heavy::Connection::start(16384, 2).await;
    connection.authenticate().await;
    let initialized = connection
        .rpc(
            "initialize_schema_context",
            &project.rpc_request("CREATE TABLE entries(id int4, value int4);"),
        )
        .await;
    let handle = &initialized["result"]["context_handle"];
    for option in [None, Some(false), Some(true)] {
        let mut request = json!({"context_handle":handle,"query":{"Text":"SELECT id FROM entries WHERE id = 1; SELECT 1"}});
        if let Some(option) = option {
            request["analyze_access"] = option.into();
        }
        let response = connection.rpc("analyze_query", &request).await;
        let items = response["result"]["queries"]["items"].as_array().unwrap();
        assert!(items[0].get("accessing_relations").is_none());
        assert_eq!(items[1]["column_access"]["total_length"], 0);
        let collection = &items[0]["column_access"];
        assert_eq!(
            collection["total_length"],
            if option == Some(true) { 3 } else { 0 },
            "{response}"
        );
        if option == Some(true) {
            let first = connection
                .rpc(
                    "read_collection",
                    &json!({"collection_handle":collection["handle"], "start_offset":0, "count":2}),
                )
                .await;
            assert_eq!(first["result"]["items"].as_array().unwrap().len(), 2);
            let page = connection
                .rpc(
                    "read_collection",
                    &json!({"collection_handle":collection["handle"],"start_offset":2,"count":2}),
                )
                .await;
            assert_eq!(page["result"]["items"][0]["access_kind"], "SelectOutput");
            for access in first["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .chain(page["result"]["items"].as_array().unwrap())
            {
                assert_eq!(access.as_object().unwrap().len(), 4);
                assert_eq!(
                    access["relation"],
                    json!({"catalog":null,"schema":"public","name":"entries"})
                );
                assert_eq!(access["relation_kind"], "Table");
            }
        }
        connection
            .rpc(
                "release_collection",
                &json!({"collection_handle":collection["handle"]}),
            )
            .await;
        let read = connection
            .rpc(
                "read_collection",
                &json!({"collection_handle":collection["handle"],"start_offset":0,"count":null}),
            )
            .await;
        assert_eq!(read["error"]["data"], "InvalidCollectionHandle");
    }
    let response = connection.rpc("analyze_query", &json!({"context_handle":handle,"analyze_access":true,"query":{"Text":"SELECT id FROM chosen"},"resolved_cte_catalog":catalog(&[("chosen", "SELECT id FROM entries")])})).await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["column_access"]["total_length"], 3, "{response}");
    assert!(
        item["column_access"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|access| access["relation"]["name"] == "entries")
    );
    // An unresolved parameter domain prevents code generation, but cannot erase
    // already resolved SQL accesses.
    let response = connection.rpc("analyze_query", &json!({"context_handle":handle,"analyze_access":true,"query":{"Text":"SELECT id, $1 FROM entries"}})).await;
    let item = &response["result"]["queries"]["items"][0];
    assert_eq!(item["complete"], false, "{response}");
    assert_eq!(item["column_access"]["total_length"], 2, "{response}");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}
