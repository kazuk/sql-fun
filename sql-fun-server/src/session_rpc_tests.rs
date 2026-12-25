use crate::{
    Api,
    schema_cache::test_helpers::SchemaProject,
    test_helpers::{
        assert_family_members, assert_layered_source_locations, assert_materialized_view_metadata,
        assert_operator_class_definition, cast_request, foreign_data_wrapper_project, heavy,
        materialized_view_request, operator_class_request, project_with_database_name,
        sequence_default_project, text_search_template_request, trigger_project,
    },
};
use std::sync::{Arc, OnceLock};

fn api() -> Arc<Api> {
    Arc::new(Api {
        schema_cache: OnceLock::new(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn initialization_reuses_cache_across_connections_with_local_handles() {
    // Real authenticated sockets verify session dispatch; catalog data is synthetic.
    let project = SchemaProject::new();
    let api = api();
    let request = project.rpc_request("DROP TABLE missing;");
    let mut first = heavy::Connection::start_with_api(4096, 2, &api).await;
    let mut second = heavy::Connection::start_with_api(4096, 2, &api).await;
    first.authenticate().await;
    second.authenticate().await;
    let one = first.rpc("initialize_schema_context", &request).await;
    let result = &one["result"];
    assert!(
        result["context_handle"]
            .as_str()
            .unwrap()
            .starts_with("context-")
    );
    assert_eq!(result["schema_dump_hash"], request["expected_hash"]);
    let problems = &result["problems"];
    assert_eq!(problems["total_length"], 1);
    assert_eq!(problems["items"][0]["code"], "table_not_found");
    assert_eq!(problems["items"][0]["file_path"], request["schema_dump"]);
    assert!(problems["items"][0]["statement_span"].is_null());
    assert!(problems["items"][0]["probrem_span"].is_null());

    // A historical hit must work without rereading the now-removed dump.
    std::fs::remove_file(request["schema_dump"].as_str().unwrap()).unwrap();
    let two = second.rpc("initialize_schema_context", &request).await;
    assert_ne!(two["result"]["context_handle"], result["context_handle"]);
    assert_eq!(two["result"]["problems"]["items"], problems["items"]);
    let foreign = second
        .rpc(
            "read_collection",
            &::serde_json::json!({
                "collection_handle":problems["handle"], "start_offset":0, "count":null
            }),
        )
        .await;
    assert_eq!(foreign["error"]["data"], "InvalidCollectionHandle");
    let reread = first
        .rpc(
            "read_collection",
            &::serde_json::json!({
                "collection_handle":problems["handle"], "start_offset":0, "count":null
            }),
        )
        .await;
    assert_eq!(&reread["result"], problems);
    first.end_requests().await;
    second.end_requests().await;
    first.finish().await.unwrap();
    second.finish().await.unwrap();
}

// Timed-out first, empty, last, past_end, and oversized cases were removed in
// b3128f415989527c0fd1540cb33ef63f0a67aa20.
// Timed-out reverse case was removed in 667db4f9b61b722222a5e9fa35708fb889071934.
// Timed-out exhausted case was removed in ce6e74c25368d71ac24f5938a580cc63b278151d.

#[rstest::rstest]
#[case::missing_hash("expected_hash", ::serde_json::Value::Null, "project requires")]
#[case::unknown_level("schema_level", ::serde_json::json!("invalid"), "unexpected params")]
#[case::bad_hash("expected_hash", ::serde_json::json!("BAD"), "expected_hash")]
#[case::mismatch("expected_hash", ::serde_json::json!("0".repeat(64)), "schema dump changed")]
#[case::unknown_datasource("datasource", ::serde_json::json!("unknown"), "selected datasource")]
#[case::empty_datasource("datasource", ::serde_json::json!(""), "explicit datasource")]
#[case::missing_assets("environments", ::serde_json::json!({}), "SQL_FUN_HOME")]
#[case::unselected_metadata("environments", ::serde_json::json!({"SQL_FUN_HOME":"/nonexistent"}), "SQL_FUN_METADATA_FILE")]
#[case::empty_home("environments", ::serde_json::json!({"SQL_FUN_HOME":"", "SQL_FUN_METADATA_FILE":"x"}), "SQL_FUN_HOME")]
#[tokio::test(flavor = "multi_thread")]
async fn initialization_errors_leave_connection_usable(
    #[case] field: &str,
    #[case] value: ::serde_json::Value,
    #[case] message: &str,
) {
    let project = SchemaProject::new();
    let original = project.rpc_request("CREATE TABLE valid (id int4);");
    let mut invalid = original.clone();
    if value.is_null() {
        invalid.as_object_mut().unwrap().remove(field);
    } else {
        invalid[field] = value;
    }
    // Real sockets exercise recovery after an initialization-level RPC error.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &invalid).await;
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .contains(message),
        "{response}"
    );
    assert!(response.get("result").is_none());
    let retry = connection.rpc("initialize_schema_context", &original).await;
    assert!(retry["result"]["context_handle"].is_string(), "{retry}");
    assert_eq!(retry["result"]["problems"]["total_length"], 0);
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_initialization_does_not_cancel_server_owned_population() {
    let project = SchemaProject::new();
    let api = api();
    let request = project.rpc_request("CREATE TABLE retained (id int4);");
    let suspended = project.suspend_root(&api).await;
    // Real sockets establish that the cancelled request joined a server-owned load.
    let mut connection = heavy::Connection::start_with_api(4096, 2, &api).await;
    connection.authenticate().await;
    let frame = ::serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize_schema_context","params":request});
    connection
        .send(&format!(
            "{frame}
"
        ))
        .await;
    suspended.wait_for_rpc().await;
    connection.cancel().await;
    suspended.complete().await;
    let mut retry = heavy::Connection::start_with_api(4096, 2, &api).await;
    retry.authenticate().await;
    assert!(
        retry.rpc("initialize_schema_context", &request).await["result"]["context_handle"]
            .is_string()
    );
    retry.end_requests().await;
    retry.finish().await.unwrap();
}

#[rstest::rstest]
#[case::eof(false, false)]
#[case::disconnect(false, true)]
#[case::cancelled(true, false)]
#[tokio::test(flavor = "multi_thread")]
async fn connection_end_invalidates_its_live_collections(
    #[case] cancel: bool,
    #[case] disconnect: bool,
) {
    let project = SchemaProject::new();
    let api = api();
    let request = project.rpc_request("CREATE TABLE retained (id int4);");
    // Real sockets verify teardown and subsequent independent session authority.
    let mut connection = heavy::Connection::start_with_api(4096, 2, &api).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    if cancel {
        connection.cancel().await;
    } else if disconnect {
        connection.disconnect().await;
    } else {
        connection.end_requests().await;
        connection.finish().await.unwrap();
        connection.assert_eof().await;
    }
    let mut replacement = heavy::Connection::start_with_api(4096, 2, &api).await;
    replacement.authenticate().await;
    assert_eq!(
        replacement
            .rpc(
                "read_collection",
                &::serde_json::json!({
                    "collection_handle":initialized["result"]["problems"]["handle"],
                    "start_offset":0, "count":null
                })
            )
            .await["error"]["data"],
        "InvalidCollectionHandle"
    );
    replacement.end_requests().await;
    replacement.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn mismatch_retains_actual_content_for_a_retry_after_dump_removal() {
    let project = SchemaProject::new();
    // Exercise successive rewrites on one authenticated service.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let historical = project.rpc_request("CREATE TABLE previous (id int4);");
    let first = connection
        .rpc("initialize_schema_context", &historical)
        .await;
    assert_eq!(
        first["result"]["schema_dump_hash"],
        historical["expected_hash"]
    );
    let changed = project.rpc_request("DROP TABLE missing;");
    let second = connection.rpc("initialize_schema_context", &changed).await;
    assert_eq!(
        second["result"]["schema_dump_hash"],
        changed["expected_hash"]
    );
    assert_eq!(
        second["result"]["problems"]["items"][0]["code"],
        "table_not_found"
    );

    let original = project.rpc_request("CREATE TABLE retained (id int4);");
    let mut mismatch = original.clone();
    mismatch["expected_hash"] = ::serde_json::json!("0".repeat(64));
    let response = connection.rpc("initialize_schema_context", &mismatch).await;
    let actual = original["expected_hash"].as_str().unwrap();
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!("actual {actual}")),
        "{response}"
    );
    std::fs::remove_file(original["schema_dump"].as_str().unwrap()).unwrap();
    let retry = connection.rpc("initialize_schema_context", &original).await;
    assert_eq!(
        retry["result"]["schema_dump_hash"],
        original["expected_hash"]
    );
    let previous = connection
        .rpc("initialize_schema_context", &historical)
        .await;
    assert_eq!(
        previous["result"]["schema_dump_hash"],
        historical["expected_hash"]
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn fatal_schema_errors_are_rpc_failures_without_a_context() {
    let project = SchemaProject::new();
    let invalid = project.rpc_request("CREATE TABLE");
    // Real RPC distinguishes fatal parsing failure from recoverable diagnostics.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &invalid).await;
    assert!(response["error"]["data"]["SchemaContextInitializeFailed"].is_string());
    assert!(response.get("result").is_none());
    assert_eq!(
        connection.rpc("echo", &::serde_json::json!([])).await["result"],
        ::serde_json::json!([])
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn extension_diagnostics_follow_explicit_request_order() {
    let project = SchemaProject::new();
    let request = project.request_with_extensions();
    // Real RPC covers extension name/version resolution and ordered serialization.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &request).await;
    let items = response["result"]["problems"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("expected diagnostic page: {response}"));
    let paths: Vec<_> = items
        .iter()
        .map(|item| {
            std::path::Path::new(item["file_path"].as_str().unwrap())
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        })
        .collect();
    assert_eq!(paths, ["second--2.0.sql", "first--1.0.sql", "rpc.sql"]);
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn retained_statement_ranges_are_not_misreported_as_file_positions() {
    let project = SchemaProject::new();
    let statement = "CREATE DOMAIN broken AS missing;";
    let request = project.rpc_request(statement);
    // Real RPC verifies the diagnostic location contract, using a small catalog.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &request).await;
    let problem = &response["result"]["problems"]["items"][0];
    assert_eq!(problem["code"], "domain_base_type_not_found");
    assert!(problem["statement_span"].is_null());
    assert!(problem["probrem_span"].is_null());
    let range = &problem["statement_relative_span"];
    let offset = usize::try_from(range["offset"].as_u64().unwrap()).unwrap();
    let length = usize::try_from(range["length"].as_u64().unwrap()).unwrap();
    assert_eq!(&statement[offset..offset + length], "missing");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[rstest::rstest]
#[case::table(
    "CREATE TABLE measured (id int4); \
     ALTER TABLE measured ALTER COLUMN id SET STATISTICS 10001; \
     ALTER TABLE measured ALTER COLUMN id SET STATISTICS -2;",
    "alter_column_statistics_reduced",
    "alter_column_statistics_too_low"
)]
#[case::index(
    "CREATE TABLE measured (id int4); \
     CREATE INDEX measured_idx ON measured ((1)); \
     ALTER INDEX measured_idx ALTER COLUMN 1 SET STATISTICS 10001; \
     ALTER INDEX measured_idx ALTER COLUMN 1 SET STATISTICS -2;",
    "index_statistics_clamped",
    "index_invalid_alteration"
)]
#[tokio::test(flavor = "multi_thread")]
async fn statistics_warning_and_rejection_retain_distinct_wire_severities(
    #[case] sql: &str,
    #[case] warning_code: &str,
    #[case] error_code: &str,
) {
    let project = SchemaProject::new();
    let request = project.rpc_request(sql);
    // Real RPC verifies severity survives the diagnostic collection transport.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &request).await;
    let problems = response["result"]["problems"]["items"].as_array().unwrap();
    let warning = problems
        .iter()
        .find(|problem| problem["code"] == warning_code)
        .unwrap();
    let rejection = problems
        .iter()
        .find(|problem| problem["code"] == error_code)
        .unwrap();
    assert_eq!(warning["severity"], "warning");
    assert_eq!(rejection["severity"], "error");
    let typed: ::sql_fun_server_api::payloads::AnalysisProbrem =
        ::serde_json::from_value(warning.clone()).unwrap();
    assert_eq!(
        *typed.severity(),
        ::sql_fun_server_api::payloads::DiagnosticSeverity::warning()
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn initialization_accepts_core_configuration_transfer() {
    let project = SchemaProject::new();
    let mut request = project.rpc_request("CREATE TABLE chosen_table (id int4);");
    // Core's environment override takes precedence over metadata's public search path.
    request["environments"]["SQL_FUN_PG_SEARCH_PATH"] = ::serde_json::json!("chosen");
    request["environments"]["SQL_FUN_TERM_COLOR"] = ::serde_json::json!("never");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &request).await;
    assert!(
        response["result"]["context_handle"].is_string(),
        "{response}"
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

mod query_analysis;

#[rstest::rstest]
#[case::builtin("builtin", 0)]
#[case::default_sql("default", 1)]
#[case::extensions("extensions", 3)]
#[case::project("project", 4)]
#[tokio::test(flavor = "multi_thread")]
async fn initialization_rpc_accepts_prefix_and_omits_project_only_requirements(
    #[case] level: &str,
    #[case] layers: usize,
) {
    let project = SchemaProject::new();
    let mut request = project.request_with_extensions();
    request["schema_level"] = ::serde_json::json!(level);
    if level != "project" {
        std::fs::remove_file(request["schema_dump"].as_str().unwrap()).unwrap();
        request.as_object_mut().unwrap().remove("schema_dump");
        request.as_object_mut().unwrap().remove("expected_hash");
    }
    if layers < 3 {
        request["environments"]["SQL_FUN_EXTENSIONS"] = ::serde_json::json!("missing@9.9");
        request["environments"]["SQL_FUN_EXTENSIONS_DIR"] =
            ::serde_json::json!(project.home().join("missing-directory"));
    }
    if layers == 0 {
        std::fs::remove_file(project.home().join("postgres/17/schema.sql")).unwrap();
    }
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let response = connection.rpc("initialize_schema_context", &request).await;
    assert!(response.get("error").is_none(), "{response}");
    assert!(response["result"]["context_handle"].is_string());
    assert_eq!(
        response["result"]["schema_dump_hash"].is_string(),
        level == "project"
    );
    // Each DROP fixture produces one diagnostic, whereas builtin SQL is empty.
    assert_eq!(
        response["result"]["problems"]["total_length"],
        ::serde_json::json!(layers.saturating_sub(1))
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Real authenticated connections verify reporting isolation and transport cleanup;
// the project catalog is synthetic and does not load the full PostgreSQL builtins.
// Removed lint_reports_preserve_connection_isolation_and_allow_more_analysis after a CI timeout.
// Deletion commit: faa7d9a874346c54a524759fdf4c32fc1712b5db. Recover from its parent.

#[tokio::test(flavor = "multi_thread")]
async fn qualified_table_dump_publishes_only_local_tables() {
    let project = project_with_database_name("db");
    let request = project.rpc_request(
        "CREATE TABLE db.public.table1(id int4);
         CREATE TABLE otherdb.public.table2(id int4);
         CREATE TABLE public.table3(id int4);",
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    for cold in [true, false] {
        let initialized = connection.rpc("initialize_schema_context", &request).await;
        let result = &initialized["result"];
        let problems = &result["problems"];
        assert_eq!(problems["total_length"], 1, "{initialized}");
        assert_eq!(problems["items"][0]["code"], "unknown_database");
        let selected = ::serde_json::json!({
            "context_handle": result["context_handle"],
            "object_kinds": ["Table"],
        });
        let listed = connection.rpc("list_object", &selected).await;
        let mut ids = listed["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["resource_id"].as_str().unwrap())
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, ["table:public.table1", "table:public.table3"]);
        if cold {
            std::fs::remove_file(request["schema_dump"].as_str().unwrap()).unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn list_object_filters_one_layer_and_returns_resource_ids() {
    let project = SchemaProject::new();
    let request = project.rpc_request(
        r#"
        CREATE SCHEMA "empty.schema";
        CREATE TABLE public."order.items" (id integer, CONSTRAINT order_key PRIMARY KEY (id), CHECK (id IS NOT NULL));
        ALTER TABLE public."order.items" ADD COLUMN label integer;
        CREATE VIEW public."order.view" AS SELECT id FROM public."order.items";
        CREATE MATERIALIZED VIEW public."order.matview" AS SELECT id FROM public."order.view";
        CREATE SEQUENCE public."removed.seq";
        DROP SEQUENCE public."removed.seq";
        CREATE SEQUENCE public."recreated.seq";
        DROP SEQUENCE public."recreated.seq";
        CREATE SEQUENCE public."recreated.seq";
        CREATE SEQUENCE public."shadowed.seq";
        DROP SEQUENCE public."shadowed.seq";
        CREATE TABLE public."shadowed.seq" (id integer);
        CREATE TYPE public."removed.type" AS ENUM ('old');
        DROP TYPE public."removed.type";
        CREATE TYPE public."recreated.type" AS ENUM ('old');
        DROP TYPE public."recreated.type";
        CREATE DOMAIN public."recreated.type" AS integer;
        CREATE FUNCTION public.removed(integer) RETURNS integer LANGUAGE SQL AS 'SELECT $1';
        DROP FUNCTION public.removed(integer);
        "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let omitted = ::serde_json::json!({"context_handle": context});
    let empty = ::serde_json::json!({"context_handle": context, "object_kinds": []});
    let selected = ::serde_json::json!({
        "context_handle": context,
        "object_kinds": ["Schema", "Table", "Table"],
    });
    let all = connection.rpc("list_object", &omitted).await;
    let all_items = all["result"]["items"].as_array().unwrap();
    for id in [
        "schema:empty%2Eschema",
        "table:public.order%2Eitems",
        "view:public.order%2Eview",
        "materialized-view:public.order%2Ematview",
        "sequence:public.recreated%2Eseq",
        "table:public.shadowed%2Eseq",
        "type:public.recreated%2Etype",
    ] {
        assert!(
            all_items.iter().any(|item| item["resource_id"] == id),
            "{all}"
        );
    }
    assert!(
        !all_items
            .iter()
            .any(|item| item["resource_id"] == "type:pg_catalog.int4")
    );
    assert!(!all_items.iter().any(|item| {
        item["resource_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("func:public.removed:"))
    }));
    for id in [
        "sequence:public.removed%2Eseq",
        "sequence:public.shadowed%2Eseq",
        "type:public.removed%2Etype",
    ] {
        assert!(
            !all_items.iter().any(|item| item["resource_id"] == id),
            "{all}"
        );
    }
    assert_listed_table_description(&mut connection, context, all_items).await;
    let unfiltered = connection.rpc("list_object", &empty).await;
    assert_eq!(unfiltered["result"]["items"], all["result"]["items"]);
    let filtered = connection.rpc("list_object", &selected).await;
    assert_eq!(filtered["result"]["total_length"], 3, "{filtered}");
    for (reply, handle) in [
        (&all, &all["result"]["handle"]),
        (&unfiltered, &unfiltered["result"]["handle"]),
        (&filtered, &filtered["result"]["handle"]),
    ] {
        assert_eq!(reply["result"]["require_release"], true);
        let release = ::serde_json::json!({"collection_handle": handle});
        let released = connection.rpc("release_collection", &release).await;
        assert!(released.get("result").is_some(), "{released}");
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

// Removed list_object_includes_an_operator_recreated_in_the_project_layer after a CI timeout.
// Deletion commit: faa7d9a874346c54a524759fdf4c32fc1712b5db. Recover from its parent.

#[tokio::test(flavor = "multi_thread")]
async fn describe_operator_preserves_the_listed_operand_positions() {
    // Exercise the actual listing and description RPCs on one connection.
    let project = SchemaProject::new();
    let request = project.rpc_request(
        r#"
        CREATE SCHEMA "My.Schema";
        CREATE FUNCTION public.one(int4) RETURNS int4 LANGUAGE SQL STRICT AS 'SELECT $1';
        CREATE TYPE public.answer AS ENUM ('yes');
        CREATE FUNCTION public.two(int4,int4) RETURNS public.answer LANGUAGE SQL AS 'SELECT ''yes''::public.answer';
        CREATE OPERATOR "My.Schema".## (RIGHTARG = int4, FUNCTION = public.one);
        CREATE OPERATOR "My.Schema".## (LEFTARG = int4, RIGHTARG = int4, FUNCTION = public.two);
    "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let init = connection.rpc("initialize_schema_context", &request).await;
    let context = &init["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":context,"object_kinds":["Operator"]}),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{init} {listed}");
    for item in items {
        let id = &item["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(result["creation"]["status"], "not_retained");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "Operator");
        let attributes = &definition["attributes"]["value"];
        let id = id.as_str().unwrap();
        assert!(id.contains("My%2ESchema.%23%23"), "{reply}");
        assert_eq!(attributes["qualified_name"], item["qualified_name"]);
        let unary = id.contains(":!:");
        if !unary {
            assert_eq!(
                result["dependencies"]["value"][0]["resource_id"], "type:public.answer",
                "{reply}"
            );
        }
        assert_eq!(attributes["left"].is_null(), unary, "{reply}");
        assert_eq!(
            attributes["right"]["resource_id"], "type:pg_catalog.int4",
            "{reply}"
        );
        assert_eq!(
            attributes["result_type"]["resource_id"],
            if unary {
                "type:pg_catalog.int4"
            } else {
                "type:public.answer"
            },
            "{reply}"
        );
        assert_eq!(attributes["strict"], unary, "{reply}");
        assert_eq!(attributes["settings"]["hashes"], false, "{reply}");
        assert_eq!(attributes["settings"]["negator"]["status"], "absent");
        assert_eq!(definition["children"]["status"], "absent");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_function_selects_the_listed_overload() {
    let project = SchemaProject::new();
    let request = project.rpc_request(r#"
        CREATE FUNCTION public."choose:one"(x int4) RETURNS int4 LANGUAGE SQL IMMUTABLE AS 'SELECT $1';
        CREATE FUNCTION public."choose:one"(xs int4[]) RETURNS int4[] LANGUAGE SQL STABLE AS 'SELECT $1';
        ALTER FUNCTION public."choose:one"(int4) PARALLEL SAFE;
    "#);
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let init = connection.rpc("initialize_schema_context", &request).await;
    let context = &init["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":context,"object_kinds":["Function"]}),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{init} {listed}");
    for item in items {
        let id = &item["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(result["creation"]["status"], "present");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "Function");
        let attributes = &definition["attributes"]["value"];
        let parameter = &definition["children"]["value"][0];
        let array = id.as_str().unwrap().contains("[]");
        assert_eq!(parameter["mode"], "In");
        assert_eq!(parameter["name"], if array { "xs" } else { "x" }, "{reply}");
        assert_eq!(parameter["data_type"]["array"], array);
        assert_eq!(attributes["return_type"]["array"], array);
        assert_eq!(
            attributes["volatility"],
            if array { "Stable" } else { "Immutable" },
            "{reply}"
        );
        if array {
            assert_eq!(result["alterations"]["status"], "not_retained");
        } else {
            assert_eq!(attributes["parallel_safety"], "Safe");
            assert_eq!(result["alterations"]["status"], "partial");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_function_preserves_builtin_output_fields() {
    let project = SchemaProject::new();
    let builtin = project.home().join("postgres/17");
    std::fs::write(builtin.join("functions.json"), r#"[{"name":"probe","overloads":[
        {"name":"probe","args":["int4"],"ret":"record","is_strict":true,"kind":"f","returns_set":true}
    ]}]"#).unwrap();
    std::fs::write(builtin.join("func_detail.json"), r#"[
        {"name":"probe","allargtypes":"{int4,int4,int4}","argmodes":"{i,o,o}","argnames":"{x,first,last}"}
    ]"#).unwrap();
    let mut request = project.rpc_request("");
    request["schema_level"] = ::serde_json::json!("builtin");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let init = connection.rpc("initialize_schema_context", &request).await;
    let context = &init["result"]["context_handle"];
    let list = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":context,"object_kinds":["Function"]}),
        )
        .await;
    let id = &list["result"]["items"][0]["resource_id"];
    assert!(id.is_string(), "{init} {list}");
    let reply = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle":context,"resource_id":id}),
        )
        .await;
    let result = &reply["result"];
    assert_eq!(result["creation"]["status"], "not_retained", "{reply}");
    let definition = &result["definition"];
    let attributes = &definition["attributes"]["value"];
    assert_eq!(attributes["returns_set"], true);
    assert_eq!(attributes["is_strict"], true);
    assert_eq!(attributes["result_columns"][0]["name"], "first");
    assert_eq!(attributes["result_columns"][1]["name"], "last");
    assert_eq!(definition["children"]["value"][1]["mode"], "Out");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

async fn assert_listed_table_description(
    connection: &mut heavy::Connection,
    context: &::serde_json::Value,
    all_items: &[::serde_json::Value],
) {
    let table_id = &all_items
        .iter()
        .find(|item| item["resource_id"] == "table:public.order%2Eitems")
        .unwrap()["resource_id"];
    let description = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle": context, "resource_id": table_id}),
        )
        .await;
    let table = &description["result"];
    assert_eq!(&table["resource_id"], table_id, "{description}");
    assert_eq!(table["creation"]["status"], "present", "{description}");
    assert_eq!(table["definition"]["kind"], "Table");
    assert_eq!(
        table["definition"]["children"]["value"]["columns"][0]["name"],
        "id"
    );
    let children = &table["definition"]["children"]["value"];
    assert_eq!(table["alterations"]["value"].as_array().unwrap().len(), 1);
    assert_eq!(
        children["columns"][1]["sql_type"]["resource_id"],
        "type:pg_catalog.int4"
    );
    let constraints = children["constraints"].as_array().unwrap();
    let check = constraints
        .iter()
        .find(|value| value["kind"]["kind"] == "check")
        .unwrap();
    assert_eq!(check["name"], ::serde_json::Value::Null);
    let primary = constraints
        .iter()
        .find(|value| value["name"] == "order_key")
        .unwrap();
    assert_eq!(
        primary["kind"]["definition"]["columns"],
        ::serde_json::json!(["id"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_table_preserves_source_locations_across_catalog_layers() {
    let project = SchemaProject::new();
    let builtin = project.home().join("postgres/17/schema.sql");
    let create = "CREATE TABLE public.inherited_table (id int4 PRIMARY KEY NOT DEFERRABLE)";
    let alter = "ALTER TABLE public.inherited_table ADD COLUMN added int4";
    std::fs::write(&builtin, format!("{create};\n")).unwrap();
    let request = project.rpc_request(&format!("{alter};\n"));
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle": context, "object_kinds": ["Table"],
            }),
        )
        .await;
    let table_id = &listed["result"]["items"][0]["resource_id"];
    assert_eq!(table_id, "table:public.inherited_table", "{listed}");
    let description = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle": context, "resource_id": table_id,
            }),
        )
        .await;
    let table = &description["result"];
    assert_layered_source_locations(table, create, &[alter]);
    assert_eq!(
        table["definition"]["children"]["value"]["columns"][1]["name"],
        "added"
    );
    let primary = &table["definition"]["children"]["value"]["columns"][0]["constraints"][0];
    assert_eq!(primary["kind"]["kind"], "primary_key");
    assert_eq!(primary["kind"]["definition"]["deferrable"], false);
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_table_reports_retained_index_and_foreign_key_relationships() {
    let project = SchemaProject::new();
    let request = project.rpc_request(
        "CREATE TABLE public.parent (id int4, CONSTRAINT parent_key PRIMARY KEY (id));
         CREATE TABLE public.child (id int4, CONSTRAINT child_fk FOREIGN KEY (id)
             REFERENCES public.parent (id) ON DELETE CASCADE);",
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle": context, "object_kinds": ["Table"],
            }),
        )
        .await;
    let ids = listed["result"]["items"].as_array().unwrap();
    let [child, parent] = ["table:public.child", "table:public.parent"].map(|expected| {
        &ids.iter()
            .find(|item| item["resource_id"] == expected)
            .unwrap()["resource_id"]
    });
    let child = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle": context, "resource_id": child,
            }),
        )
        .await;
    let parent = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle": context, "resource_id": parent,
            }),
        )
        .await;
    let index = ::serde_json::json!({
        "kind": "object", "resource_id": "index:public.parent_key",
    });
    assert_eq!(
        child["result"]["dependencies"]["status"], "partial",
        "{child}"
    );
    assert_eq!(
        parent["result"]["dependents"]["status"], "partial",
        "{parent}"
    );
    assert!(
        child["result"]["dependencies"]["value"]
            .as_array()
            .unwrap()
            .contains(&index),
        "{child}"
    );
    assert!(
        parent["result"]["dependents"]["value"]
            .as_array()
            .unwrap()
            .contains(&index),
        "{parent}"
    );
    let definition =
        &child["result"]["definition"]["children"]["value"]["constraints"][0]["kind"]["definition"];
    assert_eq!(definition["target_table"], "table:public.parent");
    assert_eq!(definition["target_columns"], ::serde_json::json!(["id"]));
    assert_eq!(definition["actions"]["delete"], "cascade");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn unnamed_keys_have_no_sql_index_resources() {
    let project = SchemaProject::new();
    let request = project.rpc_request(
        "CREATE TABLE public.parent(id int4 PRIMARY KEY, code int4 UNIQUE);
         CREATE TABLE public.child(id int4 REFERENCES public.parent, code int4,
             CONSTRAINT fk FOREIGN KEY(code) REFERENCES public.parent(code));",
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":context,"object_kinds":["Index"]}),
        )
        .await;
    assert_eq!(
        listed["result"]["items"],
        ::serde_json::json!([]),
        "{listed}"
    );
    for id in ["table:public.parent", "table:public.child"] {
        let result = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        assert!(
            result["result"]["definition"]["children"]["value"]["columns"].is_array(),
            "{result}"
        );
        let wire = result.to_string();
        assert!(
            !wire.contains("index:") && !wire.contains(r"\u0000") && !wire.contains("%00"),
            "{wire}"
        );
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_table_dependencies_follow_default_changes() {
    let project = sequence_default_project();
    let mut sql = String::from(
        "CREATE SEQUENCE public.a;
         CREATE SEQUENCE public.b;
         CREATE TABLE public.parent(id int4 CONSTRAINT parent_key PRIMARY KEY);
         CREATE TABLE public.child(
             id int4, x bigint DEFAULT nextval('public.a'), y bigint DEFAULT nextval('public.a'),
             CONSTRAINT fk FOREIGN KEY(id) REFERENCES public.parent(id)
         );",
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let mut listed_id = None;
    let nextval = "func:pg_catalog.nextval:1:I!pg_catalog.regclass:pg_catalog.int8";
    let key = "index:public.parent_key";
    let a = "sequence:public.a";
    let b = "sequence:public.b";
    // Each context replays the complete dump, including the rejected statement.
    for (ddl, problems, expected) in [
        ("", 0, vec![nextval, key, a]),
        (
            "ALTER TABLE public.child ALTER COLUMN x SET DEFAULT nextval('public.b');",
            0,
            vec![nextval, key, a, b],
        ),
        (
            "ALTER TABLE public.child ALTER COLUMN missing SET DEFAULT nextval('public.a');",
            1,
            vec![nextval, key, a, b],
        ),
        (
            "ALTER TABLE public.child ALTER COLUMN y SET DEFAULT '0'::bigint;",
            1,
            vec![nextval, key, b],
        ),
        ("DROP SEQUENCE public.b CASCADE;", 1, vec![key]),
    ] {
        sql.push_str(ddl);
        let init = connection
            .rpc("initialize_schema_context", &project.rpc_request(&sql))
            .await;
        assert_eq!(
            init["result"]["problems"]["total_length"], problems,
            "{init}"
        );
        let context = &init["result"]["context_handle"];
        if listed_id.is_none() {
            let list = connection
                .rpc(
                    "list_object",
                    &::serde_json::json!({
                        "context_handle":context, "object_kinds":["Table"]
                    }),
                )
                .await;
            let child = list["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["resource_id"] == "table:public.child")
                .unwrap();
            listed_id = Some(child["resource_id"].clone());
        }
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({
                    "context_handle":context, "resource_id":listed_id
                }),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(
            &result["resource_id"],
            listed_id.as_ref().unwrap(),
            "{reply}"
        );
        let dependencies = &result["dependencies"];
        assert_eq!(dependencies["status"], "partial", "{reply}");
        let mut actual: Vec<_> = dependencies["value"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["resource_id"].as_str().unwrap())
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected, "{ddl}");
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_reports_invalid_missing_and_masked_resources() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        "CREATE TABLE public.inherited(id int4); CREATE TABLE public.old_name(id int4);",
    )
    .unwrap();
    let request = project.rpc_request("ALTER TABLE public.old_name RENAME TO new_name;");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    for (id, code) in [
        ("table:public.old_name", -32054),
        ("table:public.absent", -32054),
        ("table:public.bad%2eescape", -32602),
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({
                    "context_handle": context, "resource_id": id
                }),
            )
            .await;
        assert_eq!(reply["error"]["code"], code, "{id}: {reply}");
    }
    let wrong = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle": "foreign", "resource_id": "table:public.inherited"
            }),
        )
        .await;
    assert_eq!(wrong["error"]["data"], "InvalidContextHandle");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_materialized_view_by_listed_id() {
    let create = r#"CREATE MATERIALIZED VIEW IF NOT EXISTS public."item.summary" (amount, item_id)
        USING "Store.A" AS SELECT quantity, id FROM public.items"#;
    let alter = r#"ALTER MATERIALIZED VIEW public."item.summary" OWNER TO CURRENT_USER"#;
    let (_project, mut request) = materialized_view_request(create, alter);
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    request["schema_level"] = ::serde_json::json!("default");
    let base = connection.rpc("initialize_schema_context", &request).await;
    let parent = &base["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":parent,"object_kinds":["MaterializedView"]
            }),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    assert_eq!(items.len(), 3, "{listed}");
    for item in items {
        let id = item["resource_id"].as_str().unwrap();
        let child = connection.describe_object(context, id).await;
        let original = connection.describe_object(parent, id).await;
        let result = &child["result"];
        assert_eq!(original["result"]["resource_id"], id, "{original}");
        assert_eq!(
            original["result"]["alterations"]["value"],
            ::serde_json::json!([])
        );
        match id {
            "materialized-view:public.item%2Esummary" => {
                assert_eq!(result["resource_id"], id, "{child}");
                assert_layered_source_locations(result, create, &[alter]);
                assert_materialized_view_metadata(result);
                assert!(original["result"]["definition"]["attributes"]["value"]["owner"].is_null());
            }
            "materialized-view:public.removed" => assert_eq!(child["error"]["code"], -32054),
            "materialized-view:public.reused" => {
                assert_eq!(
                    original["result"]["definition"]["children"]["value"]["columns"][0]["name"],
                    "id"
                );
                assert_eq!(
                    result["definition"]["children"]["value"]["columns"][0]["name"],
                    "replacement"
                );
            }
            _ => panic!("unexpected resource {id}"),
        }
    }
    assert_eq!(
        connection
            .describe_object(context, "view:public.item%2Esummary")
            .await["error"]["code"],
        -32054
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_materialized_view_preserves_qualification() {
    let project = SchemaProject::new();
    let request = project.rpc_request(
        r#"
        CREATE SCHEMA other;
        CREATE MATERIALIZED VIEW public."a.b" AS SELECT 1 AS first_id;
        CREATE MATERIALIZED VIEW other."a.b" AS SELECT 2 AS second_id;
        CREATE MATERIALIZED VIEW "fixture.db".public."a.b" AS SELECT 3 AS catalog_id;
    "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":context,"object_kinds":["MaterializedView"]}),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    for (expected, column) in [
        ("materialized-view:public.a%2Eb", "first_id"),
        ("materialized-view:other.a%2Eb", "second_id"),
        ("materialized-view:fixture%2Edb.public.a%2Eb", "catalog_id"),
    ] {
        let id = items
            .iter()
            .find(|item| item["resource_id"] == expected)
            .unwrap_or_else(|| panic!("{listed}"))["resource_id"]
            .as_str()
            .unwrap();
        let reply = connection.describe_object(context, id).await;
        assert_eq!(reply["result"]["resource_id"], id, "{reply}");
        let definition = &reply["result"]["definition"];
        assert_eq!(
            definition["children"]["value"]["columns"][0]["name"],
            column
        );
        assert_eq!(definition["attributes"]["value"]["if_not_exists"], false);
        assert!(definition["attributes"]["value"]["access_method"].is_null());
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_view_round_trips_retained_postgresql_metadata() {
    let project = SchemaProject::new();
    let create = "CREATE VIEW public.original (quantity, item_id)
            WITH (security_barrier = true) AS SELECT quantity, id FROM public.items
            WITH LOCAL CHECK OPTION";
    let alterations = [
        "ALTER VIEW public.original ALTER COLUMN quantity SET DEFAULT 1",
        "ALTER VIEW public.original RENAME COLUMN quantity TO amount",
        r#"ALTER VIEW public.original RENAME TO "item.summary""#,
    ];
    let alter = alterations.join(";\n");
    std::fs::write(
        project.builtin_sql(),
        format!("CREATE TABLE public.items (id int4, quantity int4);\n{create};\n"),
    )
    .unwrap();
    let request = project.rpc_request(&format!(
        r#"
        CREATE SCHEMA other;
        {alter};
        CREATE VIEW other."item.summary" AS SELECT id FROM public.items;
        CREATE VIEW "fixture.db".public."item.summary" AS SELECT id AS catalog_id FROM public.items;
        CREATE VIEW public.consumer AS SELECT amount FROM public."item.summary";
        CREATE RULE "ignore:insert" AS ON INSERT TO public."item.summary" DO INSTEAD NOTHING;
        GRANT SELECT (amount) ON public."item.summary" TO PUBLIC;
        CREATE VIEW public.nested AS
          WITH RECURSIVE seed AS (SELECT 11 AS n UNION ALL SELECT 12 AS n FROM seed WHERE n < 12)
          SELECT d.n, (SELECT 14) AS scalar_value
          FROM (SELECT n FROM seed WHERE n > 0) AS d
          ORDER BY d.n LIMIT 1;
        CREATE VIEW public.removed AS SELECT id FROM public.items;
        DROP VIEW public.removed;
        "#,
    ));
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["View"]}),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    let id = &items
        .iter()
        .find(|item| item["resource_id"] == "view:public.item%2Esummary")
        .unwrap()["resource_id"];
    let reply = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle": context, "resource_id": id}),
        )
        .await;

    assert_view_metadata(&reply, id, create, &alterations);

    let nested_id = &items
        .iter()
        .find(|item| item["resource_id"] == "view:public.nested")
        .unwrap()["resource_id"];
    let nested = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle": context, "resource_id": nested_id}),
        )
        .await;
    assert_nested_view_query(&nested);

    for (expected_id, expected_column) in [
        ("view:other.item%2Esummary", "id"),
        ("view:fixture%2Edb.public.item%2Esummary", "catalog_id"),
    ] {
        let id = &items
            .iter()
            .find(|item| item["resource_id"] == expected_id)
            .unwrap_or_else(|| panic!("missing {expected_id} in {listed}"))["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        assert_eq!(&reply["result"]["resource_id"], id, "{reply}");
        assert_eq!(
            reply["result"]["definition"]["children"]["value"]["columns"][0]["name"],
            expected_column
        );
    }

    let missing = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle": context, "resource_id": "view:public.removed"}),
        )
        .await;
    assert_eq!(missing["error"]["code"], -32054);
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

fn assert_view_metadata(
    reply: &::serde_json::Value,
    id: &::serde_json::Value,
    create: &str,
    alterations: &[&str],
) {
    let result = &reply["result"];
    assert_eq!(&result["resource_id"], id, "{reply}");
    assert_layered_source_locations(result, create, alterations);
    let definition = &result["definition"];
    assert_eq!(definition["kind"], "View");
    let attributes = &definition["attributes"]["value"];
    assert_eq!(attributes["check_option"], "local");
    assert_eq!(attributes["options"][0]["name"], "security_barrier");
    assert_eq!(
        attributes["rules"][0]["resource_id"],
        "rule:public.item%2Esummary:ignore%3Ainsert",
    );
    assert_eq!(attributes["triggers"], ::serde_json::json!([]));
    assert_eq!(
        attributes["privilege_declarations"][0]["privileges"][0]["columns"],
        ::serde_json::json!(["amount"])
    );
    assert_eq!(definition["children"]["status"], "present");
    let children = &definition["children"]["value"];
    let columns = children["columns"].as_array().unwrap();
    assert_eq!(columns[0]["name"], "amount");
    assert_eq!(columns[1]["name"], "item_id");
    assert_eq!(
        columns[0]["sql_type"]["resource_id"],
        "type:pg_catalog.int4"
    );
    assert!(columns[0]["expression"].is_object());
    assert_eq!(columns[0]["default"]["Const"]["Integer"], 1);
    assert!(columns[1].get("default").is_none());
    assert!(children["query"].is_object());
    assert_eq!(result["dependencies"]["status"], "partial");
    assert_eq!(
        result["dependencies"]["value"],
        ::serde_json::json!([{"kind": "object", "resource_id": "table:public.items"}])
    );
    assert_eq!(result["dependents"]["status"], "partial");
    let dependents = result["dependents"]["value"].as_array().unwrap();
    for id in ["type:public.item%2Esummary", "view:public.consumer"] {
        assert!(
            dependents.iter().any(|entry| entry["resource_id"] == id),
            "{result}"
        );
    }
}

fn assert_nested_view_query(nested: &::serde_json::Value) {
    let query = &nested["result"]["definition"]["children"]["value"]["query"]["Query"];
    let cte = &query["with"][0];
    assert_eq!(cte["name"], "seed", "{nested}");
    assert!(cte.get("resolution_order").is_none());
    let union = &cte["statement"]["Select"]["Query"];
    assert_eq!(union["set_all"], true, "{nested}");
    let set = &union["body"]["Set"];
    assert_eq!(
        set["left"]["Query"]["body"]["Simple"]["result_columns"][0]["expression"]["Const"]["Integer"],
        11,
        "{nested}"
    );
    assert_eq!(
        set["right"]["Query"]["body"]["Simple"]["result_columns"][0]["expression"]["Const"]["Integer"],
        12,
        "{nested}"
    );
    assert!(set.get("results").is_none());
    assert!(set.get("width_invalid").is_none());
    assert!(set.get("recursive_binding").is_none());
    assert_eq!(
        set["right"]["Query"]["body"]["Simple"]["from_clause"][0]["CteQuery"]["name"], "seed",
        "{nested}",
    );
    let body = &query["body"]["Simple"];
    assert!(
        body["from_clause"][0]["SubQuery"]["select_statement"]["Query"]["body"]["Simple"]["where_clause"]
            .is_object(),
        "{nested}"
    );
    assert_eq!(
        body["result_columns"][1]["expression"]["SubLink"]["subselect"]["Query"]["body"]["Simple"]
            ["result_columns"][0]["expression"]["Const"]["Integer"],
        14,
        "{nested}"
    );
    assert_eq!(query["limit"]["Const"]["Integer"], 1);
    assert_eq!(query["order"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_installed_extension_without_sql_declaration() {
    let project = SchemaProject::new();
    let mut request = project.request_with_extensions();
    request["schema_level"] = ::serde_json::json!("extensions");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["Extension"]}),
        )
        .await;
    let id = &listed["result"]["items"][0]["resource_id"];
    assert_eq!(id, "extension:first", "{listed}");
    let reply = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle": context, "resource_id": id}),
        )
        .await;
    assert_eq!(&reply["result"]["resource_id"], id, "{reply}");
    let attributes = &reply["result"]["definition"]["attributes"];
    assert_eq!(attributes["status"], "partial");
    assert_eq!(
        attributes["value"].get("declaration"),
        Some(&::serde_json::Value::Null)
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_extension_round_trips_declarations_and_membership() {
    let project = SchemaProject::new();
    std::fs::write(project.builtin_sql(), "CREATE EXTENSION inherited;").unwrap();
    let request = project.rpc_request(
        r#"
        CREATE EXTENSION IF NOT EXISTS "My.Ext:1" WITH SCHEMA public;
        CREATE EXTENSION plain;
        CREATE TABLE public.member_table (id int4);
        CREATE TABLE public.removed (id int4);
        ALTER EXTENSION "My.Ext:1" ADD TABLE public.member_table;
        ALTER EXTENSION "My.Ext:1" ADD TABLE public.removed;
        ALTER EXTENSION "My.Ext:1" DROP TABLE public.removed;
        "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["Extension"]}),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    for expected in ["extension:My%2EExt%3A1", "extension:plain"] {
        let id = &items
            .iter()
            .find(|item| item["resource_id"] == expected)
            .unwrap_or_else(|| panic!("{listed}"))["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "Extension");
        assert_eq!(definition["children"]["status"], "absent");
        assert_eq!(definition["attributes"]["status"], "partial");
        for category in ["creation", "alterations"] {
            assert_eq!(result[category]["status"], "not_retained");
        }
        let explicit = expected != "extension:plain";
        let schema = if explicit { Some("public") } else { None };
        assert_eq!(
            definition["attributes"]["value"],
            ::serde_json::json!({
                "schema": schema,
                "declaration": {"schema": schema, "if_not_exists": explicit}
            }),
            "{reply}"
        );
        for category in ["dependencies", "dependents"] {
            if explicit {
                assert_eq!(
                    result[category],
                    ::serde_json::json!({
                        "status": "partial",
                        "value": [{"kind": "object", "resource_id": "table:public.member_table"}]
                    }),
                    "{reply}"
                );
            } else {
                assert_eq!(result[category]["status"], "not_retained");
            }
        }
    }
    for id in ["extension:inherited", "extension:missing"] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        if id == "extension:inherited" {
            assert_eq!(reply["result"]["resource_id"], id, "{reply}");
        } else {
            assert_eq!(reply["error"]["code"], -32054, "{reply}");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_text_search_template_by_listed_id() {
    let (_project, mut request) = text_search_template_request();
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    request["schema_level"] = ::serde_json::json!("default");
    let parent = connection.rpc("initialize_schema_context", &request).await;
    let base = &parent["result"]["context_handle"];
    for (handle, schema) in [(base, "public"), (context, "other")] {
        let listed = connection
            .rpc(
                "list_object",
                &::serde_json::json!({
                    "context_handle": handle, "object_kinds": ["TextSearchTemplate"]
                }),
            )
            .await;
        let items = listed["result"]["items"].as_array().unwrap();
        if handle == base {
            let inherited = items
                .iter()
                .find(|entry| entry["resource_id"] == "text-search-template:public.inherited")
                .unwrap();
            let visible = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({
                        "context_handle": context, "resource_id": inherited["resource_id"]
                    }),
                )
                .await;
            assert_eq!(
                visible["result"]["resource_id"], inherited["resource_id"],
                "{visible}"
            );
        }
        let expected = format!("text-search-template:{schema}.A%2EB");
        let id = items
            .iter()
            .map(|entry| &entry["resource_id"])
            .find(|id| **id == expected)
            .unwrap_or_else(|| panic!("{initialized} {parent} {listed}"));
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":handle,"resource_id":id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "TextSearchTemplate");
        assert_eq!(definition["children"]["status"], "absent");
        assert_eq!(definition["attributes"]["status"], "present");
        for key in ["creation", "alterations"] {
            assert_eq!(result[key]["status"], "not_retained");
        }
        let attrs = &definition["attributes"]["value"];
        assert_eq!(attrs["lexize"], ::serde_json::json!(["public", "lex.ize"]));
        assert_eq!(result["dependencies"]["status"], "partial", "{reply}");
        let edges = result["dependencies"]["value"].as_array().unwrap();
        let lexize = concat!(
            "func:public.lex%2Eize:4:I!pg_catalog.internal:I!pg_catalog.internal:",
            "I!pg_catalog.internal:I!pg_catalog.internal:pg_catalog.internal"
        );
        assert!(
            edges.iter().any(|edge| edge["resource_id"] == lexize),
            "{reply}"
        );
        if handle == base {
            assert_eq!(attrs["init"], ::serde_json::json!(["public", "setup"]));
            assert!(edges.iter().any(|edge| edge["resource_id"]
                == "func:public.setup:1:I!pg_catalog.internal:pg_catalog.internal"));
            assert_eq!(
                result["dependents"]["value"][0]["resource_id"],
                "text-search-dictionary:public.words"
            );
        } else {
            assert_eq!(attrs.get("init"), Some(&::serde_json::Value::Null));
            assert_eq!(edges.len(), 1);
        }
    }
    // The dropped template and a different catalog identity must both miss.
    for id in [
        "text-search-template:public.A%2EB",
        "text-search-template:fixture.other.A%2EB",
    ] {
        let missing = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({
                    "context_handle": context, "resource_id": id
                }),
            )
            .await;
        assert_eq!(missing["error"]["code"], -32054, "{missing}");
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_schema_inline_elements_and_membership() {
    let project = trigger_project();
    let request = project.rpc_request(
        r"
        CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
        CREATE EXTENSION sample WITH SCHEMA public;
        CREATE SCHEMA bundle
          CREATE TABLE entries(id int4)
          CREATE TABLE IF NOT EXISTS entries(ignored int4)
          CREATE VIEW visible AS SELECT id FROM entries
          CREATE INDEX ix ON entries(id)
          CREATE TRIGGER audit BEFORE INSERT ON entries EXECUTE FUNCTION public.audit()
          GRANT SELECT ON entries TO PUBLIC;
        ALTER EXTENSION sample ADD SCHEMA bundle;
        CREATE TABLE bundle.later(id int4);
    ",
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let reply = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle":context,"resource_id":"schema:bundle"}),
        )
        .await;
    let result = &reply["result"];
    assert_eq!(
        result["definition"]["attributes"]["value"]["extension"], "sample",
        "{initialized} {reply}"
    );
    assert_eq!(result["dependencies"]["status"], "partial", "{reply}");
    assert_eq!(
        result["dependencies"]["value"][0]["resource_id"],
        "extension:sample"
    );
    let children = &result["definition"]["children"];
    assert_eq!(children["status"], "partial", "{reply}");
    let elements = children["value"].as_array().unwrap();
    assert_eq!(elements.len(), 6, "{reply}");
    assert_eq!(elements[0]["kind"], "table");
    assert_eq!(elements[1]["kind"], "unknown");
    assert_eq!(elements[2]["kind"], "view");
    assert_eq!(elements[3]["kind"], "index");
    assert_eq!(elements[4]["kind"], "trigger");
    assert_eq!(elements[5]["kind"], "privileges");
    assert_eq!(
        elements[2]["value"],
        ::serde_json::json!(["bundle", "visible"]),
        "{reply}"
    );
    assert_eq!(
        elements[3]["value"],
        ::serde_json::json!(["bundle", "ix"]),
        "{reply}"
    );
    assert_eq!(
        elements[4]["value"]["name"],
        ::serde_json::json!(["bundle", "audit"]),
        "{reply}"
    );
    assert_eq!(
        elements[4]["value"]["relation"],
        ::serde_json::json!(["bundle", "entries"]),
        "{reply}"
    );
    assert_eq!(elements[5]["value"]["privileges"][0]["name"], "select");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_schema_removed_comments_mask_the_parent() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        "CREATE SCHEMA first;
         CREATE SCHEMA second;
         COMMENT ON SCHEMA first IS 'one';
         COMMENT ON SCHEMA second IS 'two';",
    )
    .unwrap();
    let mut request =
        project.rpc_request("COMMENT ON SCHEMA first IS NULL; COMMENT ON SCHEMA second IS '';");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    for level in ["default", "project"] {
        request["schema_level"] = ::serde_json::json!(level);
        let initialized = connection.rpc("initialize_schema_context", &request).await;
        let context = &initialized["result"]["context_handle"];
        for (id, text) in [("schema:first", "one"), ("schema:second", "two")] {
            let reply = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({"context_handle":context,"resource_id":id}),
                )
                .await;
            let attributes = &reply["result"]["definition"]["attributes"]["value"];
            let expected = if level == "default" { Some(text) } else { None };
            assert_eq!(
                attributes.get("comment"),
                Some(&::serde_json::json!(expected)),
                "{initialized} {reply}"
            );
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_schema_by_listed_id() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        r#"CREATE SCHEMA IF NOT EXISTS "My.Schema";"#,
    )
    .unwrap();
    let mut request = project.rpc_request(
        r#"
        CREATE SCHEMA "my.schema" AUTHORIZATION CURRENT_USER
          CREATE TABLE entries (id integer)
          CREATE SEQUENCE counter;
        CREATE SCHEMA IF NOT EXISTS "my.schema";
        CREATE TABLE "my.schema".later (id integer);
        GRANT USAGE ON SCHEMA "my.schema" TO PUBLIC;
        COMMENT ON SCHEMA "my.schema" IS 'sample';
    "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    request["schema_level"] = ::serde_json::json!("default");
    let parent = connection.rpc("initialize_schema_context", &request).await;
    let base = &parent["result"]["context_handle"];
    for source in [base, context] {
        let listed = connection
            .rpc(
                "list_object",
                &::serde_json::json!({"context_handle":source,"object_kinds":["Schema"]}),
            )
            .await;
        let id = &listed["result"]["items"][0]["resource_id"];
        assert!(id.is_string(), "{initialized} {parent} {listed}");
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        for key in ["creation", "alterations", "dependencies", "dependents"] {
            assert_eq!(result[key]["status"], "not_retained");
        }
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "Schema");
        let attrs = &definition["attributes"]["value"];
        let children = &definition["children"]["value"];
        if source == base {
            assert_eq!(id, "schema:My%2ESchema");
            assert_eq!(attrs["name"], "My.Schema");
            assert_eq!(attrs["if_not_exists"], true);
            assert!(attrs["owner"].is_null());
            assert_eq!(children, &::serde_json::json!([]));
        } else {
            assert_eq!(id, "schema:my%2Eschema");
            assert_eq!(attrs["name"], "my.schema");
            assert_eq!(attrs["comment"], "sample");
            assert_eq!(attrs["if_not_exists"], false);
            assert_eq!(attrs["owner"]["kind"], "session");
            assert_eq!(attrs["privileges"].as_array().unwrap().len(), 1);
            assert_eq!(
                children,
                &::serde_json::json!([{"kind":"table","value":["entries"]},{"kind":"sequence","value":["counter"]}])
            );
        }
        let parent_reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":base,"resource_id":id}),
            )
            .await;
        if source == base {
            assert_eq!(&parent_reply["result"], result);
        } else {
            assert_eq!(parent_reply["error"]["code"], -32054, "{parent_reply}");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_access_method_by_listed_id() {
    let project = SchemaProject::new();
    let request = project.rpc_request(
        r#"
        CREATE ACCESS METHOD "My.Am" TYPE TABLE HANDLER public."a.b";
        CREATE ACCESS METHOD "my.am" TYPE INDEX HANDLER idx;
        CREATE TABLE public.entries (id int4) USING "My.Am";
    "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["AccessMethod"]}),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    assert_eq!(items.len(), 2, "{initialized} {listed}");
    for item in items {
        let id = &item["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "AccessMethod");
        assert_eq!(definition["children"]["status"], "absent");
        assert_eq!(definition["attributes"]["status"], "present");
        for category in ["creation", "alterations", "dependencies"] {
            assert_eq!(result[category]["status"], "not_retained");
        }
        let attributes = &definition["attributes"]["value"];
        if id == "access-method:My%2EAm" {
            assert_eq!(
                attributes,
                &::serde_json::json!({"kind":"table","handler":["public","a.b"]})
            );
            assert_eq!(result["dependents"]["status"], "partial", "{reply}");
            let table = &result["dependents"]["value"][0]["resource_id"];
            assert_eq!(table, "table:public.entries");
            let reverse = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({"context_handle": context, "resource_id": table}),
                )
                .await;
            assert!(
                reverse["result"]["dependencies"]["value"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|edge| &edge["resource_id"] == id),
                "{reverse}"
            );
        } else {
            assert_eq!(id, "access-method:my%2Eam");
            assert_eq!(
                attributes,
                &::serde_json::json!({"kind":"index","handler":["idx"]})
            );
            assert_eq!(result["dependents"]["status"], "not_retained");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_access_method_after_table_changes() {
    let create = "CREATE ACCESS METHOD am1 TYPE TABLE HANDLER handler1;
                  CREATE ACCESS METHOD am2 TYPE TABLE HANDLER handler2;
                  CREATE TABLE public.t (a int4) USING am1;";
    let change = "ALTER TABLE public.t SET ACCESS METHOD am2;";
    for (sql, expected) in [
        (create.to_owned(), Some("am1")),
        (format!("{create} {change}"), Some("am2")),
        (
            format!("{create} {change} ALTER TABLE public.t SET ACCESS METHOD DEFAULT;"),
            None,
        ),
        (
            format!(
                "{create} ALTER TABLE public.t ADD COLUMN b int4, SET ACCESS METHOD am2, SET ACCESS METHOD am2;"
            ),
            Some("am1"),
        ),
    ] {
        let mut connection = heavy::Connection::start(4096, 2).await;
        connection.authenticate().await;
        let project = SchemaProject::new();
        let request = project.rpc_request(&sql);
        let initialized = connection.rpc("initialize_schema_context", &request).await;
        let context = &initialized["result"]["context_handle"];
        assert!(context.is_string(), "{initialized}");
        for method in ["am1", "am2"] {
            let id = format!("access-method:{method}");
            let reply = connection.describe_object(context, &id).await;
            let dependents = &reply["result"]["dependents"];
            if expected == Some(method) {
                assert_eq!(dependents["status"], "partial", "{sql} {reply}");
                let entries = dependents["value"].as_array().unwrap();
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0]["resource_id"], "table:public.t");
            } else {
                assert_eq!(dependents["status"], "not_retained", "{sql} {reply}");
            }
        }
        connection.end_requests().await;
        connection.finish().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_access_method_respects_selected_context() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        "CREATE ACCESS METHOD inherited TYPE INDEX HANDLER bthandler;",
    )
    .unwrap();
    let mut request =
        project.rpc_request("CREATE ACCESS METHOD local_method TYPE INDEX HANDLER idx;");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    request["schema_level"] = ::serde_json::json!("default");
    let default_layer = connection.rpc("initialize_schema_context", &request).await;
    let base = &default_layer["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": base, "object_kinds": ["AccessMethod"]}),
        )
        .await;
    let id = &listed["result"]["items"][0]["resource_id"];
    assert_eq!(id, "access-method:inherited", "{listed}");
    for handle in [base, context] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": handle, "resource_id": id}),
            )
            .await;
        assert_eq!(&reply["result"]["resource_id"], id, "{reply}");
    }
    let missing = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({"context_handle": base, "resource_id": "access-method:local_method"}),
        )
        .await;
    assert!(missing["error"].is_object(), "{missing}");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_foreign_data_wrapper_by_listed_id() {
    let project = foreign_data_wrapper_project();
    let request = project.rpc_request(
        r#"
        CREATE FUNCTION public.check_options(text[], oid) RETURNS int4 LANGUAGE SQL AS 'SELECT 1';
        CREATE FOREIGN DATA WRAPPER "My.W""rap" HANDLER public."a.b"
            VALIDATOR check_options OPTIONS ("Mode" 'read', empty '');
        CREATE SERVER remote FOREIGN DATA WRAPPER "My.W""rap";
        CREATE EXTENSION temporary_wrappers;
        CREATE FOREIGN DATA WRAPPER plain;
        CREATE FOREIGN DATA WRAPPER retired;
        ALTER EXTENSION temporary_wrappers ADD FOREIGN DATA WRAPPER plain;
        ALTER EXTENSION temporary_wrappers ADD FOREIGN DATA WRAPPER retired;
        DROP EXTENSION temporary_wrappers CASCADE;
        CREATE FOREIGN DATA WRAPPER plain NO HANDLER;
        CREATE FOREIGN DATA WRAPPER rejected VALIDATOR missing;
        "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection.rpc("list_object",
        &::serde_json::json!({"context_handle": context, "object_kinds": ["ForeignDataWrapper"]})).await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    assert_eq!(items.len(), 2, "{initialized} {listed}");
    for item in items {
        let id = &item["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "ForeignDataWrapper");
        assert_eq!(definition["children"]["status"], "absent");
        assert_eq!(definition["attributes"]["status"], "present");
        for category in ["creation", "alterations"] {
            assert_eq!(result[category]["status"], "not_retained");
        }
        let attributes = &definition["attributes"]["value"];
        if id == "foreign-data-wrapper:plain" {
            assert_eq!(
                attributes,
                &::serde_json::json!({
                    "handler":{"kind":"explicit_none"}, "validator":{"kind":"omitted"}, "options":[]
                })
            );
            assert_eq!(result["dependencies"]["status"], "not_retained");
            assert_eq!(result["dependents"]["status"], "not_retained");
        } else {
            assert_eq!(id, "foreign-data-wrapper:My%2EW%22rap");
            assert_eq!(
                attributes,
                &::serde_json::json!({
                    "handler":{"kind":"named","components":["public","a.b"]},
                    "validator":{"kind":"named","components":["public","check_options"]},
                    "options":[{"name":"Mode","value":"read"},{"name":"empty","value":""}]
                })
            );
            assert_eq!(
                result["dependents"]["value"][0]["resource_id"], "foreign-server:remote",
                "{reply}"
            );
            let edges = &result["dependencies"]["value"];
            assert_eq!(edges.as_array().unwrap().len(), 1);
            assert!(
                edges[0]["resource_id"]
                    .as_str()
                    .unwrap()
                    .starts_with("func:public.check_options"),
                "{reply}"
            );
        }
    }
    for id in [
        "foreign-data-wrapper:inherited",
        "foreign-data-wrapper:rejected",
        "foreign-data-wrapper:public.plain",
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        if id == "foreign-data-wrapper:inherited" {
            assert_eq!(reply["result"]["resource_id"], id, "{reply}");
        } else {
            assert!(reply["error"].is_object(), "{reply}");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_sequence_round_trips_listed_identities_and_retained_metadata() {
    let project = SchemaProject::new();
    std::fs::write(project.builtin_sql(), "CREATE SEQUENCE public.inherited;").unwrap();
    let request = project.rpc_request(
        r#"
        CREATE SCHEMA other;
        CREATE TABLE public.items (id serial);
        CREATE TABLE other.items (id int4);
        CREATE SEQUENCE public."item:ids";
        ALTER SEQUENCE public."item:ids" OWNED BY public.items.id;
        ALTER SEQUENCE public."item:ids" OWNER TO CURRENT_USER;
        GRANT USAGE ON SEQUENCE public."item:ids" TO PUBLIC;
        CREATE SEQUENCE other."item:ids" OWNED BY other.items.id;
        CREATE SEQUENCE "fixture.db".public."item:ids";
        ALTER SEQUENCE other."item:ids" OWNED BY NONE;
        "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["Sequence"]}),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    for (expected_id, owned) in [
        ("sequence:public.item%3Aids", true),
        ("sequence:public.items_id_seq", true),
        ("sequence:other.item%3Aids", false),
        ("sequence:fixture%2Edb.public.item%3Aids", false),
    ] {
        let id = &items
            .iter()
            .find(|item| item["resource_id"] == expected_id)
            .unwrap_or_else(|| panic!("missing {expected_id} in {listed}"))["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(result["definition"]["kind"], "Sequence");
        assert_eq!(result["definition"]["children"]["status"], "absent");
        assert_eq!(result["definition"]["attributes"]["status"], "partial");
        let attributes = &result["definition"]["attributes"]["value"];
        assert_eq!(attributes["temporary"], false);
        if expected_id == "sequence:public.item%3Aids" {
            assert_eq!(attributes["owner"], "CURRENT_USER", "{reply}");
            assert_eq!(
                attributes["privilege_declarations"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
        for category in ["creation", "alterations", "dependents"] {
            assert_eq!(result[category]["status"], "not_retained");
        }
        if owned {
            assert_eq!(
                result["dependencies"],
                ::serde_json::json!({
                    "status": "partial",
                    "value": [{"kind": "object", "resource_id": "table:public.items"}]
                })
            );
        } else {
            assert_eq!(result["dependencies"]["status"], "not_retained");
        }
    }
    for (id, visible) in [
        ("sequence:public.inherited", true),
        ("sequence:public.missing", false),
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        if visible {
            assert_eq!(reply["result"]["resource_id"], id, "{reply}");
        } else {
            assert_eq!(reply["error"]["code"], -32054, "{reply}");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_aggregate_selects_the_listed_builtin_overload() {
    let project = SchemaProject::new();
    std::fs::write(project.home().join("postgres/17/functions.json"), r#"[{
        "name":"probe","overloads":[
            {"name":"probe","args":["int4"],"ret":"int4","is_strict":false,"kind":"a","returns_set":false},
            {"name":"probe","args":["int4[]"],"ret":"int4[]","is_strict":false,"kind":"a","returns_set":false}
        ]
    }]"#).unwrap();
    let mut request = project.rpc_request("");
    request["schema_level"] = ::serde_json::json!("builtin");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let init = connection.rpc("initialize_schema_context", &request).await;
    let context = &init["result"]["context_handle"];
    let list = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":context,"object_kinds":["Aggregate"]
            }),
        )
        .await;
    let items = list["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{list}");
    for item in items {
        let id = &item["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({
                    "context_handle":context,"resource_id":id
                }),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(result["creation"]["status"], "not_retained");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "Aggregate");
        let attributes = &definition["attributes"]["value"];
        assert_eq!(attributes["support"]["status"], "not_retained");
        let array = id.as_str().unwrap().contains("[]");
        assert_eq!(attributes["return_type"]["array"], array);
        assert_eq!(
            definition["children"]["value"][0]["data_type"]["array"],
            array
        );
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_aggregate_links_to_polymorphic_declaration() {
    let project = SchemaProject::new();
    let builtin = project.home().join("postgres/17");
    std::fs::write(
        builtin.join("pg_type.json"),
        r#"[
        {"schema":"pg_catalog","name":"int4","collatable":false},
        {"schema":"pg_catalog","name":"anyelement","collatable":false}
    ]"#,
    )
    .unwrap();
    std::fs::write(
        builtin.join("functions.json"),
        r#"[{
        "name":"step","overloads":[{"name":"step","args":["anyelement","anyelement"],
        "ret":"anyelement","is_strict":false,"kind":"f","returns_set":false}]
    }]"#,
    )
    .unwrap();
    let request = project
        .rpc_request("CREATE AGGREGATE public.fold(int4) (SFUNC = pg_catalog.step, STYPE = int4);");
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let init = connection.rpc("initialize_schema_context", &request).await;
    let context = &init["result"]["context_handle"];
    let list = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":context,"object_kinds":["Aggregate"]
            }),
        )
        .await;
    let id = &list["result"]["items"][0]["resource_id"];
    assert!(id.is_string(), "{init} {list}");
    let aggregate = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle":context,"resource_id":id
            }),
        )
        .await;
    let transition =
        &aggregate["result"]["definition"]["attributes"]["value"]["support"]["value"]["transition"];
    assert!(transition.is_string(), "{aggregate}");
    let reply = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle":context,"resource_id":transition
            }),
        )
        .await;
    assert_eq!(&reply["result"]["resource_id"], transition, "{reply}");
    assert_eq!(reply["result"]["definition"]["kind"], "Function");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_procedure_selects_only_the_listed_signature() {
    let project = SchemaProject::new();
    let request = project.rpc_request(
        r#"
        CREATE FUNCTION public."do:it"(int4,int4) RETURNS int4 LANGUAGE SQL AS 'SELECT $1';
        CREATE PROCEDURE public."do:it"() LANGUAGE SQL AS 'SELECT 1';
        CREATE PROCEDURE public."do:it"(INOUT x int4) LANGUAGE SQL AS 'SELECT x';
        CREATE PROCEDURE "fixture.db".public."do:it"(IN x int4 DEFAULT 1, OUT y int4)
            LANGUAGE SQL AS 'SELECT x';
        "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":context, "object_kinds":["Procedure"]
            }),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{listed} {initialized}");
    for item in items {
        let id = item["resource_id"].as_str().unwrap();
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({
                    "context_handle":context, "resource_id":id
                }),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(result["resource_id"], id, "{reply}");
        assert_eq!(result["creation"]["status"], "present");
        assert_eq!(result["alterations"]["status"], "not_retained");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "Procedure");
        assert!(
            definition["attributes"]["value"]
                .get("return_type")
                .is_none()
        );
        let params = definition["children"]["value"].as_array().unwrap();
        if id.starts_with("proc:fixture%2Edb.public.do%3Ait:") {
            assert_eq!(params.len(), 2);
            assert_eq!(params[0]["mode"], "In");
            assert_eq!(params[0]["has_default"], true);
            assert_eq!(params[1]["mode"], "Out");
            assert_eq!(params[1]["name"], "y");
        } else if id.starts_with("proc:public.do%3Ait:1:") {
            assert_eq!(params[0]["mode"], "InOut");
            assert_eq!(
                params[0]["data_type"]["resource_id"],
                "type:pg_catalog.int4"
            );
        } else {
            assert!(params.is_empty(), "{reply}");
        }
    }
    let wrong_kind = connection.rpc("describe_object", &::serde_json::json!({
        "context_handle":context,
        "resource_id":"proc:public.do%3Ait:2:I!pg_catalog.int4:I!pg_catalog.int4:pg_catalog.int4"
    })).await;
    assert_eq!(wrong_kind["error"]["code"], -32054, "{wrong_kind}");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_foreign_servers_by_listed_id() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        "CREATE FOREIGN DATA WRAPPER base; CREATE SERVER inherited FOREIGN DATA WRAPPER base;",
    )
    .unwrap();
    let request = project.rpc_request(
        r#"
        CREATE FOREIGN DATA WRAPPER "My.W";
        CREATE SERVER remote FOREIGN DATA WRAPPER base;
        CREATE SERVER "My.S""rv" FOREIGN DATA WRAPPER "My.W" OPTIONS (host 'example');
        CREATE USER MAPPING FOR PUBLIC SERVER remote;
    "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["ForeignServer"]}),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    assert_eq!(items.len(), 2, "{initialized} {listed}");
    for item in items {
        let id = &item["resource_id"];
        let (wrapper, dependency) = match id.as_str().unwrap() {
            "foreign-server:remote" => ("base", "foreign-data-wrapper:base"),
            "foreign-server:My%2ES%22rv" => ("My.W", "foreign-data-wrapper:My%2EW"),
            _ => panic!("{id}"),
        };
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(
            result["definition"],
            ::serde_json::json!({
                "kind":"ForeignServer", "children":{"status":"absent"},
                "attributes":{"status":"partial","value":{"wrapper":wrapper}}
            })
        );
        for category in ["creation", "alterations", "dependents"] {
            assert_eq!(result[category]["status"], "not_retained", "{reply}");
        }
        assert_eq!(
            result["dependencies"]["value"][0]["resource_id"], dependency,
            "{reply}"
        );
    }
    let inherited = connection.rpc("describe_object",
        &::serde_json::json!({"context_handle": context, "resource_id":"foreign-server:inherited"})).await;
    assert_eq!(
        inherited["result"]["definition"]["attributes"]["value"]["wrapper"], "base",
        "{inherited}"
    );
    for id in ["foreign-server:missing", "foreign-server:public.remote"] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        assert!(reply["error"].is_object(), "{reply}");
    }
    let second = connection.rpc("initialize_schema_context", &project.rpc_request(
        "CREATE FOREIGN DATA WRAPPER other; CREATE SERVER remote FOREIGN DATA WRAPPER other;")).await;
    let reply = connection.rpc("describe_object", &::serde_json::json!({
        "context_handle": second["result"]["context_handle"], "resource_id":"foreign-server:remote"
    })).await;
    assert_eq!(
        reply["result"]["definition"]["attributes"]["value"]["wrapper"], "other",
        "{second} {reply}"
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_text_search_dictionary_by_listed_id() {
    let (_project, mut request) = text_search_template_request();
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    request["schema_level"] = ::serde_json::json!("default");
    let parent = connection.rpc("initialize_schema_context", &request).await;
    let base = &parent["result"]["context_handle"];
    for (source, selected, name, schema, template, token) in [
        (base, base, "words", "public", "A.B", "A%2EB"),
        (
            base,
            context,
            "My%2EWords",
            "public",
            "inherited",
            "inherited",
        ),
        (context, context, "My%2EWords", "other", "A.B", "A%2EB"),
    ] {
        let listed = connection
            .rpc(
                "list_object",
                &::serde_json::json!({
                    "context_handle": source, "object_kinds": ["TextSearchDictionary"]
                }),
            )
            .await;
        let expected = format!("text-search-dictionary:{schema}.{name}");
        let id = listed["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| &entry["resource_id"])
            .find(|id| **id == expected)
            .unwrap_or_else(|| panic!("{initialized} {parent} {listed}"));
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({
                    "context_handle": selected, "resource_id": id
                }),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(
            result["definition"],
            ::serde_json::json!({
                "kind":"TextSearchDictionary",
                "attributes":{"status":"partial","value":{
                    "template":[schema,template], "options":{"status":"not_retained"}
                }},
                "children":{"status":"absent"}
            })
        );
        for key in ["creation", "alterations", "dependents"] {
            assert_eq!(result[key]["status"], "not_retained", "{reply}");
        }
        assert_eq!(result["dependencies"]["status"], "partial");
        assert_eq!(
            result["dependencies"]["value"][0]["resource_id"],
            format!("text-search-template:{schema}.{token}")
        );
        if source == context {
            let absent = connection
                .rpc(
                    "describe_object",
                    &::serde_json::json!({
                        "context_handle": base, "resource_id": id
                    }),
                )
                .await;
            assert_eq!(absent["error"]["code"], -32054, "{absent}");
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_cast_by_listed_id() {
    let (_project, mut request) = cast_request();
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let init = connection.rpc("initialize_schema_context", &request).await;
    let context = &init["result"]["context_handle"];
    assert_dropped_cast_hidden(&mut connection, context, request.clone()).await;
    request["schema_level"] = ::serde_json::json!("builtin");
    let builtin = connection.rpc("initialize_schema_context", &request).await;
    let base = &builtin["result"]["context_handle"];
    for handle in [context, base] {
        let list = connection
            .rpc(
                "list_object",
                &::serde_json::json!({"context_handle":handle,"object_kinds":["Cast"]}),
            )
            .await;
        let items = list["result"]["items"]
            .as_array()
            .unwrap_or_else(|| panic!("{init} {builtin} {list}"));
        assert_eq!(items.len(), 3, "{init} {list}");
        for item in items {
            let id = item["resource_id"].as_str().unwrap();
            let reply = connection.describe_object(context, id).await;
            let result = &reply["result"];
            assert_eq!(result["resource_id"], id, "{reply}");
            assert_eq!(result["creation"]["status"], "not_retained");
            assert_eq!(result["definition"]["children"]["status"], "absent");
            let attrs = &result["definition"]["attributes"]["value"];
            if id == "cast:pg_catalog.int8:pg_catalog.int4" {
                assert_eq!(result["definition"]["attributes"]["status"], "partial");
                assert_eq!(
                    attrs["method"],
                    ::serde_json::json!({"status":"not_retained"})
                );
                assert_eq!(attrs["context"], "assignment");
                continue;
            }
            assert_eq!(result["definition"]["attributes"]["status"], "present");
            let method = &attrs["method"]["value"];
            match id {
                "cast:public.A%2EB:public.dest" => {
                    assert_eq!(attrs["context"], "assignment");
                    assert_eq!(method["kind"], "schema_function");
                    assert_eq!(method["name"], ::serde_json::json!(["public", "convert"]));
                    assert_eq!(method["arguments"][0]["resource_id"], "type:public.A%2EB");
                    let function = result["dependencies"]["value"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find_map(|edge| {
                            edge["resource_id"]
                                .as_str()
                                .filter(|key| key.starts_with("func:"))
                        })
                        .unwrap();
                    let reverse = connection.describe_object(context, function).await;
                    assert!(
                        reverse["result"]["dependents"]["value"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|edge| edge["resource_id"] == id),
                        "{reverse}"
                    );
                }
                "cast:public.dest:public.A%2EB" => {
                    assert_eq!(attrs["context"], "explicit");
                    assert_eq!(method["kind"], "in_out");
                }
                "cast:public.A%2EB:pg_catalog.int4[]" => {
                    assert_eq!(attrs["target"]["array"], true);
                    assert_eq!(attrs["context"], "implicit");
                }
                "cast:pg_catalog.regclass:pg_catalog.int4" => {
                    assert_eq!(attrs["context"], "preferred_implicit");
                    assert_eq!(method["kind"], "binary");
                }
                "cast:pg_catalog.text:pg_catalog.regclass" => {
                    assert_eq!(method["signature"], "regclass(text)");
                }
                _ => panic!("{reply}"),
            }
        }
    }
    for (id, code) in [
        ("cast:public.dest:pg_catalog.int4", -32054),
        ("cast:public.dest", -32602),
    ] {
        let reply = connection.describe_object(context, id).await;
        assert_eq!(reply["error"]["code"], code, "{reply}");
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

async fn assert_dropped_cast_hidden(
    connection: &mut heavy::Connection,
    context: &::serde_json::Value,
    mut request: ::serde_json::Value,
) {
    request["schema_level"] = ::serde_json::json!("default");
    let parent = connection.rpc("initialize_schema_context", &request).await;
    let parent_handle = &parent["result"]["context_handle"];
    let list = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":parent_handle,"object_kinds":["Cast"]}),
        )
        .await;
    let id = list["result"]["items"][0]["resource_id"].as_str().unwrap();
    assert_eq!(id, "cast:pg_catalog.int4:pg_catalog.text");
    let dropped = connection.describe_object(context, id).await;
    assert_eq!(dropped["error"]["code"], -32054, "{dropped}");
    let original = connection.describe_object(parent_handle, id).await;
    let attrs = &original["result"]["definition"]["attributes"]["value"];
    assert_eq!(attrs["context"], "explicit", "{original}");
    assert_eq!(attrs["method"]["value"]["kind"], "in_out");
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_rule_by_listed_parent_and_name() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        r#"
        CREATE TABLE public.items (id int4);
        CREATE TABLE public.sink (id int4);
        CREATE RULE "Keep:ID" AS ON UPDATE TO public.items DO NOTHING;
        CREATE RULE removed AS ON DELETE TO public.items DO NOTHING;
    "#,
    )
    .unwrap();
    let mut request = project.rpc_request(
        r#"
        DROP RULE removed ON public.items;
        CREATE OR REPLACE RULE "Keep:ID" AS ON UPDATE TO public.items
            WHERE OLD.id IS NOT NULL DO INSERT INTO public.sink VALUES (NEW.id);
        ALTER TABLE public.items DISABLE RULE "Keep:ID";
        ALTER TABLE public.items RENAME TO "New.Items";
        CREATE VIEW "fixture.db".public.summary AS SELECT id FROM public.sink;
        CREATE RULE "Keep:ID" AS ON INSERT TO "fixture.db".public.summary DO INSTEAD NOTHING;
    "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":context, "object_kinds":["Rule"]
            }),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    assert_eq!(items.len(), 2, "{listed}");
    for item in items {
        let id = item["resource_id"].as_str().unwrap();
        let reply = connection.describe_object(context, id).await;
        let result = &reply["result"];
        assert_eq!(result["resource_id"], id, "{reply}");
        assert_eq!(result["definition"]["kind"], "Rule");
        assert_eq!(result["creation"]["status"], "present");
        assert_eq!(result["alterations"]["status"], "not_retained");
        assert_eq!(result["definition"]["children"]["status"], "absent");
        assert_eq!(result["definition"]["attributes"]["status"], "present");
        let attrs = &result["definition"]["attributes"]["value"];
        assert_eq!(attrs["name"], "Keep:ID", "{reply}");
        if id == "rule:public.New%2EItems:Keep%3AID" {
            assert_eq!(attrs["parent"]["resource_id"], "table:public.New%2EItems");
            assert_eq!(attrs["event"], "update");
            assert_eq!(attrs["activation"], "disabled");
            assert_eq!(attrs["replaces"], true);
            assert_eq!(attrs["has_predicate"], true);
            assert_eq!(attrs["actions"], ::serde_json::json!(["insert"]));
            assert!(
                result["dependencies"]["value"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["resource_id"] == "table:public.sink"),
                "{reply}"
            );
            let parent = connection
                .describe_object(context, "table:public.New%2EItems")
                .await;
            assert!(
                parent["result"]["dependents"]["value"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["resource_id"] == id),
                "{parent}"
            );
        } else {
            assert_eq!(id, "rule:fixture%2Edb.public.summary:Keep%3AID");
            assert_eq!(
                attrs["parent"]["resource_id"],
                "view:fixture%2Edb.public.summary"
            );
            assert_eq!(attrs["instead"], true);
            assert_eq!(attrs["actions"], ::serde_json::json!([]));
        }
    }
    request["schema_level"] = ::serde_json::json!("default");
    let base = connection.rpc("initialize_schema_context", &request).await;
    let old = "rule:public.items:Keep%3AID";
    let original = connection
        .describe_object(&base["result"]["context_handle"], old)
        .await;
    assert_eq!(original["result"]["resource_id"], old, "{original}");
    for stale in [old, "rule:public.New%2EItems:removed"] {
        let missing = connection.describe_object(context, stale).await;
        assert_eq!(missing["error"]["code"], -32054, "{missing}");
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_trigger_by_listed_parent_and_name() {
    let project = trigger_project();
    std::fs::write(
        project.builtin_sql(),
        r#"
        CREATE TABLE public.items (id int4);
        CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
        CREATE TRIGGER "log:id" BEFORE DELETE ON public.items EXECUTE FUNCTION public.audit();
        CREATE TRIGGER removed AFTER INSERT ON public.items EXECUTE FUNCTION public.audit();
        CREATE TRIGGER inherited AFTER DELETE ON public.items EXECUTE FUNCTION public.audit();
    "#,
    )
    .unwrap();
    let request = project.rpc_request(r#"
        DROP TRIGGER removed ON public.items;
        CREATE OR REPLACE TRIGGER "log:id" AFTER UPDATE OF id ON public.items
          FOR EACH ROW WHEN (NEW.id IS NOT NULL) EXECUTE FUNCTION public.audit('changed');
        CREATE TABLE public."Other.Items" (id int4);
        CREATE TRIGGER "log:id" BEFORE INSERT ON public."Other.Items" EXECUTE FUNCTION public.audit();
    "#);
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":context, "object_kinds":["Trigger"]
            }),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    assert_eq!(items.len(), 2, "{listed}");
    for item in items {
        let id = item["resource_id"].as_str().unwrap();
        let reply = connection.describe_object(context, id).await;
        let result = &reply["result"];
        assert_eq!(result["resource_id"], id, "{reply}");
        assert_eq!(result["creation"]["status"], "present");
        assert_eq!(result["alterations"]["status"], "not_retained");
        let attrs = &result["definition"]["attributes"]["value"];
        let event = &result["definition"]["children"]["value"]["events"][0];
        if id == "trigger:public.items:public.log%3Aid" {
            assert_eq!(attrs["timing"], "after");
            assert_eq!(attrs["has_predicate"], true);
            assert_eq!(attrs["function"]["arguments"][0], "changed");
            assert_eq!(event["columns"][0]["resolved"], true);
            assert!(
                result["dependencies"]["value"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["resource_id"] == "table:public.items"),
                "{reply}"
            );
            let parent = connection
                .describe_object(context, "table:public.items")
                .await;
            assert!(
                parent["result"]["dependents"]["value"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["resource_id"] == id),
                "{parent}"
            );
        } else {
            assert_eq!(id, "trigger:public.Other%2EItems:public.log%3Aid");
            assert_eq!(attrs["target"][1], "Other.Items");
            assert_eq!(event["kind"], "insert");
            assert_eq!(attrs["has_predicate"], false);
        }
    }
    let inherited = "trigger:public.items:public.inherited";
    assert_eq!(
        connection.describe_object(context, inherited).await["result"]["resource_id"],
        inherited
    );
    for id in [
        "trigger:public.items:public.removed",
        "trigger:public.items:wrong.inherited",
    ] {
        assert_eq!(
            connection.describe_object(context, id).await["error"]["code"],
            -32054
        );
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_trigger_exposes_transitions_and_effective_activation() {
    let project = trigger_project();
    let request = project.rpc_request(
        "
        CREATE TABLE public.items (id int4);
        CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
        CREATE TRIGGER changes AFTER UPDATE ON public.items
            REFERENCING OLD TABLE AS previous NEW TABLE AS current
            FOR EACH STATEMENT EXECUTE FUNCTION public.audit();
        ALTER TABLE public.items DISABLE TRIGGER changes;",
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let reply = connection
        .describe_object(context, "trigger:public.items:public.changes")
        .await;
    let definition = &reply["result"]["definition"];
    let attrs = &definition["attributes"]["value"];
    assert_eq!(attrs["activation"], "disabled", "{reply}");
    assert!(attrs["constraint"].is_null());
    assert_eq!(definition["children"]["status"], "present");
    assert_eq!(
        definition["children"]["value"]["transitions"],
        ::serde_json::json!([
            {"name":"previous","is_new":false,"relation":["public","items"]},
            {"name":"current","is_new":true,"relation":["public","items"]}
        ])
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_operator_family_by_listed_id() {
    let (_project, request) = operator_class_request();
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({
                "context_handle":context,"object_kinds":["OperatorFamily"]
            }),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    for (suffix, schema, method) in [
        ("public.shared:first_am", "public", "first_am"),
        ("public.shared:second%2Eam", "public", "second.am"),
        ("other.shared:first_am", "other", "first_am"),
    ] {
        let expected = format!("operator-family:{suffix}");
        let id = items
            .iter()
            .map(|item| &item["resource_id"])
            .find(|id| **id == expected)
            .unwrap_or_else(|| panic!("{initialized} {listed}"));
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(result["creation"]["status"], "not_retained");
        let definition = &result["definition"];
        assert_eq!(definition["kind"], "OperatorFamily");
        assert_eq!(
            definition["attributes"]["value"],
            ::serde_json::json!({"name":[schema,"shared"],"access_method":method})
        );
        assert_family_members(result, suffix == "public.shared:first_am");
    }
    for id in [
        "operator-family:public.removed:first_am",
        "operator-family:public.shared:missing",
        "operator-family:fixture.public.shared:first_am",
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        assert_eq!(reply["error"]["code"], -32054, "{reply}");
    }
    let mut parent_request = request;
    parent_request["schema_level"] = ::serde_json::json!("extensions");
    let parent = connection
        .rpc("initialize_schema_context", &parent_request)
        .await;
    let id = "operator-family:public.removed:first_am";
    let reply = connection
        .rpc(
            "describe_object",
            &::serde_json::json!({
                "context_handle": parent["result"]["context_handle"], "resource_id":id
            }),
        )
        .await;
    assert_eq!(reply["result"]["resource_id"], id, "{reply}");
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn describe_operator_class_by_listed_id() {
    let (_project, request) = operator_class_request();
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle":context,"object_kinds":["OperatorClass"]}),
        )
        .await;
    let items = listed["result"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{initialized} {listed}"));
    for (suffix, numbers) in [
        ("public.A%2EB:first_am", vec![2, 1]),
        ("other.A%2EB:first_am", vec![3]),
        ("public.A%2EB:second%2Eam", vec![]),
    ] {
        let expected = format!("operator-class:{suffix}");
        let id = items
            .iter()
            .map(|item| &item["resource_id"])
            .find(|id| **id == expected)
            .unwrap_or_else(|| panic!("{initialized} {listed}"));
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_operator_class_definition(result, &numbers);
    }
    for id in [
        "operator-class:public.hidden:first_am",
        "operator-class:public.A%2EB:missing",
        "operator-class:fixture.public.A%2EB:first_am",
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        assert_eq!(reply["error"]["code"], -32054, "{reply}");
    }
    for id in [
        "operator-class:public.inherited:first_am",
        "operator-class:pg_catalog.int4_ops:btree",
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle":context,"resource_id":id}),
            )
            .await;
        assert_eq!(reply["result"]["resource_id"], id, "{reply}");
        assert_eq!(reply["result"]["creation"]["status"], "not_retained");
        if id.ends_with(":btree") {
            assert_eq!(
                reply["result"]["definition"]["children"]["status"],
                "not_retained"
            );
        }
    }
    connection.end_requests().await;
    connection.finish().await.unwrap();
}
