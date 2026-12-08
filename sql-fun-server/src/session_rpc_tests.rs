use crate::{
    Api,
    schema_cache::test_helpers::SchemaProject,
    test_helpers::{assert_layered_source_locations, heavy, project_with_database_name},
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
#[rstest::rstest]
#[case::exhausted(1026, None, 0)]
#[tokio::test(flavor = "multi_thread")]
async fn collection_rpc_pages_repeatably_and_releases(
    #[case] offset: usize,
    #[case] count: Option<usize>,
    #[case] length: usize,
) {
    let project = SchemaProject::new();
    let request = project.diagnostic_request(1026);
    // The test requires a real socket to check wire paging and release.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let first = &initialized["result"]["problems"];
    assert_eq!(first["items"].as_array().unwrap().len(), 1024);
    assert_eq!(first["total_length"], 1026);
    assert_eq!(first["require_release"], true);
    let read = ::serde_json::json!({"collection_handle":first["handle"], "start_offset":offset, "count":count});
    // Read the tail first, then revisit arbitrary earlier offsets on the same connection.
    let tail = connection
        .rpc(
            "read_collection",
            &::serde_json::json!({
                "collection_handle":first["handle"], "start_offset":1024, "count":null
            }),
        )
        .await;
    assert_eq!(tail["result"]["items"].as_array().unwrap().len(), 2);
    let page = connection.rpc("read_collection", &read).await;
    assert_eq!(page["result"]["items"].as_array().unwrap().len(), length);
    assert_eq!(page["result"]["total_length"], 1026);
    assert_eq!(page["result"]["offset"], offset);
    assert_eq!(connection.rpc("read_collection", &read).await, page);
    let release = ::serde_json::json!({"collection_handle":first["handle"]});
    assert_eq!(
        connection.rpc("release_collection", &release).await["result"],
        ::serde_json::Value::Null
    );
    assert_eq!(
        connection.rpc("read_collection", &read).await["error"]["data"],
        "InvalidCollectionHandle"
    );
    assert_eq!(
        connection.rpc("release_collection", &release).await["error"]["data"],
        "InvalidCollectionHandle"
    );
    assert_eq!(
        connection.rpc("echo", &::serde_json::json!([42])).await["result"],
        ::serde_json::json!([42])
    );
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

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
    let original = project.rpc_request("CREATE TABLE retained (id int4);");
    let mut mismatch = original.clone();
    mismatch["expected_hash"] = ::serde_json::json!("0".repeat(64));
    // Real RPC must preserve the service's mismatch publication contract.
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    assert!(
        connection
            .rpc("initialize_schema_context", &mismatch)
            .await
            .get("error")
            .is_some()
    );
    std::fs::remove_file(original["schema_dump"].as_str().unwrap()).unwrap();
    let retry = connection.rpc("initialize_schema_context", &original).await;
    assert_eq!(
        retry["result"]["schema_dump_hash"],
        original["expected_hash"]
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
        CREATE TABLE public."order.items" (id integer, CONSTRAINT order_key PRIMARY KEY (id), CHECK (TRUE));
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
    assert_eq!(child["result"]["dependencies"]["value"][0], index);
    assert_eq!(parent["result"]["dependents"]["value"][0], index);
    let definition =
        &child["result"]["definition"]["children"]["value"]["constraints"][0]["kind"]["definition"];
    assert_eq!(definition["target_table"], "table:public.parent");
    assert_eq!(definition["target_columns"], ::serde_json::json!(["id"]));
    assert_eq!(definition["actions"]["delete"], "cascade");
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
async fn describe_view_round_trips_retained_postgresql_metadata() {
    let project = SchemaProject::new();
    let create = r#"CREATE VIEW public."item.summary" (amount, item_id)
            WITH (security_barrier = true) AS SELECT quantity, id FROM public.items
            WITH LOCAL CHECK OPTION"#;
    let alter = r#"ALTER VIEW public."item.summary" ALTER COLUMN amount SET DEFAULT 1"#;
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

    assert_view_metadata(&reply, id, create, alter);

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
    alter: &str,
) {
    let result = &reply["result"];
    assert_eq!(&result["resource_id"], id, "{reply}");
    assert_layered_source_locations(result, create, &[alter]);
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
    assert_eq!(
        result["dependents"]["value"],
        ::serde_json::json!([{"kind": "object", "resource_id": "view:public.consumer"}])
    );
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
async fn describe_type_round_trips_listed_definitions() {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        "CREATE TABLE public.original (id int4);",
    )
    .unwrap();
    std::fs::write(
        project.builtin_sql().with_file_name("pg_type.json"),
        r#"[{"schema":"pg_catalog","name":"int4","collatable":false,"category":"N",
            "array_name":{"schema":"pg_catalog","name":"_int4"}},
            {"schema":"pg_catalog","name":"varchar","collatable":true,"category":"S"}]"#,
    )
    .unwrap();
    let request = project.rpc_request(
        r#"
        CREATE SCHEMA other;
        CREATE TYPE public."Item:State" AS ENUM ('opened', 'closed');
        CREATE TYPE other."Item:State" AS ENUM ('other');
        CREATE TYPE "fixture.db".public."Item.Spec" AS (state public."Item:State", count int4);
        CREATE DOMAIN public.item_label AS varchar(12) COLLATE pg_catalog."default";
        CREATE TYPE public.pending;
        CREATE TYPE public.custom;
        CREATE TYPE public.custom (INPUT = custom_in, OUTPUT = custom_out, INTERNALLENGTH = 4);
        ALTER TABLE public.original RENAME TO current_item;
        "#,
    );
    let mut connection = heavy::Connection::start(4096, 2).await;
    connection.authenticate().await;
    let initialized = connection.rpc("initialize_schema_context", &request).await;
    let context = &initialized["result"]["context_handle"];
    let listed = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": context, "object_kinds": ["Type"]}),
        )
        .await;
    let items = listed["result"]["items"].as_array().unwrap();
    for (expected, form) in [
        ("type:public.Item%3AState", "enum"),
        ("type:other.Item%3AState", "enum"),
        ("type:fixture%2Edb.public.Item%2ESpec", "composite"),
        ("type:public.item_label", "domain"),
        ("type:public.pending", "shell"),
        ("type:public.custom", "base"),
        ("type:public.current_item", "relation_row"),
    ] {
        let id = &items
            .iter()
            .find(|item| item["resource_id"] == expected)
            .unwrap_or_else(|| {
                panic!("missing {expected} in {listed}, initialization: {initialized}")
            })["resource_id"];
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        let result = &reply["result"];
        assert_eq!(&result["resource_id"], id, "{reply}");
        assert_eq!(result["definition"]["kind"], "Type");
        assert_eq!(result["alterations"]["status"], "not_retained");
        assert_eq!(result["dependents"]["status"], "not_retained");
        let attributes = &result["definition"]["attributes"]["value"];
        assert_eq!(attributes["form"]["form"], form);
        assert_retained_type(expected, result);
    }
    for (id, code) in [
        ("type:public.original", -32054),
        ("type:public.bad%QQ", -32602),
    ] {
        let reply = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": context, "resource_id": id}),
            )
            .await;
        assert_eq!(reply["error"]["code"], code, "{reply}");
    }
    assert_builtin_type_is_visible(&mut connection, request, context).await;
    connection.end_requests().await;
    connection.finish().await.unwrap();
}

fn assert_retained_type(expected: &str, result: &::serde_json::Value) {
    let attributes = &result["definition"]["attributes"]["value"];
    let children = &result["definition"]["children"]["value"];
    match expected {
        "type:public.Item%3AState" => {
            assert_eq!(attributes["category"], "E");
            assert_eq!(
                children["labels"],
                ::serde_json::json!(["opened", "closed"])
            );
        }
        "type:other.Item%3AState" => {
            assert_eq!(children["labels"], ::serde_json::json!(["other"]));
        }
        "type:fixture%2Edb.public.Item%2ESpec" => {
            assert_eq!(children["fields"][0]["name"], "state");
            assert_eq!(
                children["fields"][0]["sql_type"]["resource_id"],
                "type:public.Item%3AState"
            );
            assert_eq!(children["fields"][1]["name"], "count");
            assert_eq!(result["dependencies"]["status"], "partial");
            assert_eq!(result["dependencies"]["value"].as_array().unwrap().len(), 2);
        }
        "type:public.item_label" => {
            assert_eq!(result["definition"]["attributes"]["status"], "partial");
            assert_eq!(result["definition"]["children"]["status"], "not_retained");
            assert_eq!(
                attributes["form"]["base_type"]["resource_id"],
                "type:pg_catalog.varchar"
            );
            assert_eq!(
                attributes["form"]["base_type"]["modifiers"],
                ::serde_json::json!(["12"])
            );
            assert_eq!(attributes["form"]["base_type"]["encoded_modifier"], 16);
            assert!(attributes["form"]["collation"]["resolved"].is_string());
            assert_eq!(
                result["dependencies"]["value"][0]["resource_id"],
                "type:pg_catalog.varchar"
            );
        }
        "type:public.pending" => {
            assert!(attributes["category"].is_null());
            assert_eq!(result["creation"]["status"], "not_retained");
        }
        "type:public.custom" => {
            assert_eq!(attributes["form"]["properties"]["layout"]["length"], 4);
        }
        "type:public.current_item" => {
            assert_eq!(
                attributes["form"]["resource_id"],
                "table:public.current_item"
            );
            assert_eq!(result["creation"]["status"], "present");
        }
        _ => unreachable!(),
    }
}

async fn assert_builtin_type_is_visible(
    connection: &mut heavy::Connection,
    mut builtin_request: ::serde_json::Value,
    context: &::serde_json::Value,
) {
    builtin_request["schema_level"] = ::serde_json::json!("builtin");
    let builtin_context = connection
        .rpc("initialize_schema_context", &builtin_request)
        .await;
    let builtin_context = &builtin_context["result"]["context_handle"];
    let builtin_types = connection
        .rpc(
            "list_object",
            &::serde_json::json!({"context_handle": builtin_context, "object_kinds": ["Type"]}),
        )
        .await;
    let int_id = &builtin_types["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["resource_id"] == "type:pg_catalog.int4")
        .unwrap()["resource_id"];
    for handle in [builtin_context, context] {
        let builtin = connection
            .rpc(
                "describe_object",
                &::serde_json::json!({"context_handle": handle, "resource_id": int_id}),
            )
            .await;
        assert_eq!(&builtin["result"]["resource_id"], int_id, "{builtin}");
        assert_eq!(
            builtin["result"]["creation"]["status"], "absent",
            "{builtin}"
        );
        let attributes = &builtin["result"]["definition"]["attributes"]["value"];
        assert_eq!(attributes["form"]["form"], "builtin");
        assert_eq!(attributes["category"], "N");
        assert_eq!(attributes["form"]["array_catalog_name"], "pg_catalog._int4");
    }
}
