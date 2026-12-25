pub(super) mod heavy;
mod lint_expectations;
mod pid_file;

pub(crate) use self::{
    lint_expectations::{LintProject, rpc, rpc_failed, rule},
    pid_file::PidFileFixture,
};

use crate::schema_cache::SchemaProject;
use ::sql_fun_server_api::payloads::InitializeSchemaArgs;

/// A canonical path and its owner for file hash cache reads.
pub(crate) fn hash_cache_file() -> (::tempfile::NamedTempFile, std::path::PathBuf) {
    let file = ::tempfile::NamedTempFile::new().unwrap();
    let path = file.path().canonicalize().unwrap();
    (file, path)
}

/// Prepare parent and project layers with inherited and masked templates.
pub(crate) fn text_search_template_request() -> (SchemaProject, ::serde_json::Value) {
    let project = SchemaProject::new();
    std::fs::write(
        project.home().join("postgres/17/pg_type.json"),
        r#"[
            {"schema":"pg_catalog","name":"int4","collatable":false},
            {"schema":"pg_catalog","name":"internal","collatable":false}
        ]"#,
    )
    .unwrap();
    std::fs::write(
        project.builtin_sql(),
        r#"
        CREATE FUNCTION public."lex.ize"(internal,internal,internal,internal)
          RETURNS internal AS 'fixture' LANGUAGE C;
        CREATE FUNCTION public.setup(internal) RETURNS internal AS 'fixture' LANGUAGE C;
        CREATE TEXT SEARCH TEMPLATE public."A.B" (INIT = public.setup, LEXIZE = public."lex.ize");
        CREATE TEXT SEARCH TEMPLATE public.inherited (LEXIZE = public."lex.ize");
        CREATE TEXT SEARCH DICTIONARY public.words (TEMPLATE = public."A.B", extra = true);
        CREATE TEXT SEARCH DICTIONARY public."My.Words" (TEMPLATE = public.inherited);
    "#,
    )
    .unwrap();
    let request = project.rpc_request(
        r#"
        CREATE SCHEMA other;
        CREATE TEXT SEARCH TEMPLATE other."A.B" (LEXIZE = public."lex.ize");
        CREATE TEXT SEARCH DICTIONARY other."My.Words" (TEMPLATE = other."A.B");
        DROP FUNCTION public.setup(internal) CASCADE;
    "#,
    );
    (project, request)
}

/// Create independent cache state for a test-owned analysis base.
pub(crate) fn create_cache_context() -> ::sql_fun_sqlast::CacheContext {
    ::sql_fun_sqlast::CacheContext::new()
}

pub(crate) fn extension_script_with_control(control: &str) -> ::sql_fun_core::ExtensionScript {
    let directory = ::tempfile::tempdir().unwrap();
    let path = directory.path();
    std::fs::write(path.join("example.control"), control).unwrap();
    std::fs::write(path.join("example--1.0.sql"), "").unwrap();
    "example@1.0"
        .parse::<::sql_fun_core::PostgresExtensionsCollection>()
        .unwrap()
        .scripts(path)
        .unwrap()
        .pop()
        .unwrap()
        .pop()
        .unwrap()
}

pub(crate) fn project_with_database_name(database: &str) -> SchemaProject {
    let project = SchemaProject::new();
    let path = project.home().join("Cargo.toml");
    let metadata = std::fs::read_to_string(&path).unwrap();
    let configured = metadata.replace(
        "[package.metadata.database.products]",
        &format!("[package.metadata.database.products]\ndatabase-name = '{database}'"),
    );
    std::fs::write(path, configured).unwrap();
    project
}

/// Prepare datasource initialization for the selected PostgreSQL extensions.
pub(crate) fn extension_initialization_request(
    project: &SchemaProject,
    selected: &str,
    files: &[(&str, &str)],
) -> InitializeSchemaArgs {
    let directory = project.home().join("postgres/17/extensions");
    std::fs::create_dir_all(&directory).unwrap();
    for (file, text) in files {
        std::fs::write(directory.join(file), text).unwrap();
    }

    let mut request = project.rpc_request("-- unused");
    request["schema_level"] = ::serde_json::json!("extensions");
    request["environments"]["SQL_FUN_EXTENSIONS"] = ::serde_json::json!(selected);
    ::serde_json::from_value(request).unwrap()
}

/// Analyze a SQLite fixture with the synthetic builtin seed.
#[cfg(feature = "sqlite")]
pub(crate) fn sqlite_schema(
    project: &SchemaProject,
    sql: &str,
) -> ::sql_fun_sqlast::ParsedSchemaDump {
    use ::sql_fun_sqlast::{SqliteDialect, context::BaseContext};

    let (args, _) = project.schema_environment();
    let metadata = ::serde_json::from_value(::serde_json::json!({
        "engine": "SQLite", "dialect": "SQLite", "search_path": ["main"],
    }))
    .unwrap();
    let base = BaseContext::new(&args, &metadata).unwrap().into();
    let dump = project.schema("sqlite.sql", sql);
    SqliteDialect::parse_schema_file(&dump, &base, &mut None, &args, &metadata).unwrap()
}

/// Check retained locations for a builtin definition altered by the RPC fixture.
pub(crate) fn assert_layered_source_locations(
    description: &::serde_json::Value,
    create: &str,
    alters: &[&str],
) {
    assert_eq!(
        description["creation"]["status"], "present",
        "{description}"
    );
    assert_eq!(
        description["alterations"]["status"], "present",
        "{description}"
    );
    assert_source_location(&description["creation"]["value"], create, "schema.sql");
    let locations = description["alterations"]["value"].as_array().unwrap();
    assert_eq!(locations.len(), alters.len(), "{description}");
    for (location, sql) in locations.iter().zip(alters) {
        assert_source_location(location, sql, "rpc.sql");
    }
}

fn assert_source_location(location: &::serde_json::Value, expected: &str, file: &str) {
    let path = std::path::Path::new(location["path"].as_str().unwrap());
    assert!(path.ends_with(file), "{location}");
    let sql = std::fs::read_to_string(path).unwrap();
    let start = usize::try_from(location["start"].as_u64().unwrap()).unwrap();
    let end = usize::try_from(location["end"].as_u64().unwrap()).unwrap();
    assert_eq!(sql[start..end].trim().trim_end_matches(';'), expected);
}

/// Minimal PostgreSQL catalog for sequence-backed column defaults.
pub(crate) fn sequence_default_project() -> SchemaProject {
    let project = SchemaProject::new();
    let builtin = project.home().join("postgres/17");
    let types = ["int4", "int8", "text", "regclass"]
        .map(|name| ::serde_json::json!({"schema":"pg_catalog", "name":name, "collatable":false}));
    std::fs::write(
        builtin.join("pg_type.json"),
        ::serde_json::to_vec(&types).unwrap(),
    )
    .unwrap();
    std::fs::write(builtin.join("functions.json"), r#"[{"name":"nextval","overloads":[{
        "name":"nextval","args":["regclass"],"ret":"int8","kind":"f","is_strict":true,"returns_set":false
    }]}]"#).unwrap();
    std::fs::write(
        builtin.join("casts.json"),
        r#"{"text":{"regclass":{
        "context":"i","func":"regclass(text)","is_prefferd":false,"method":"f"
    }}}"#,
    )
    .unwrap();
    project
}

pub(crate) fn foreign_data_wrapper_project() -> SchemaProject {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        "CREATE FOREIGN DATA WRAPPER inherited;",
    )
    .unwrap();
    std::fs::write(
        project.builtin_sql().with_file_name("pg_type.json"),
        r#"[{"schema":"pg_catalog","name":"int4","collatable":false},
            {"schema":"pg_catalog","name":"text","collatable":true},
            {"schema":"pg_catalog","name":"oid","collatable":false}]"#,
    )
    .unwrap();
    project
}

/// Prepare declared casts with inherited builtin and project identities.
pub(crate) fn cast_request() -> (SchemaProject, ::serde_json::Value) {
    let project = sequence_default_project();
    std::fs::write(
        project.home().join("postgres/17/casts.json"),
        r#"{
        "text":{"regclass":{"context":"i","func":"regclass(text)","method":"f"}},
        "int8":{"int4":{"context":"a","func":"","method":"f"}},
        "regclass":{"int4":{"context":"i","func":"","method":"b","is_prefferd":true}}
    }"#,
    )
    .unwrap();
    std::fs::write(
        project.builtin_sql(),
        "CREATE CAST (int4 AS text) WITH INOUT;",
    )
    .unwrap();
    let request = project.rpc_request(r#"
        DROP CAST (int4 AS text);
        CREATE TYPE public."A.B" AS ENUM ('x');
        CREATE TYPE public.dest AS ENUM ('y');
        CREATE FUNCTION public.convert(public."A.B") RETURNS public.dest LANGUAGE SQL AS 'SELECT NULL::public.dest';
        CREATE FUNCTION public.convert(int4) RETURNS public.dest LANGUAGE SQL AS 'SELECT NULL::public.dest';
        CREATE CAST (public."A.B" AS public.dest) WITH FUNCTION public.convert(public."A.B") AS ASSIGNMENT;
        CREATE CAST (public.dest AS public."A.B") WITH INOUT;
        CREATE CAST (public."A.B" AS int4[]) WITH INOUT AS IMPLICIT;
    "#);
    (project, request)
}

/// Supply the PostgreSQL trigger pseudo-type for offline description tests.
pub(crate) fn trigger_project() -> SchemaProject {
    let project = SchemaProject::new();
    std::fs::write(
        project.home().join("postgres/17/pg_type.json"),
        r#"[
        {"schema":"pg_catalog","name":"int4","collatable":false},
        {"schema":"pg_catalog","name":"trigger","collatable":false}
    ]"#,
    )
    .unwrap();
    project
}

/// Same-name classes across methods and schemas, including a shared family.
pub(crate) fn operator_class_request() -> (SchemaProject, ::serde_json::Value) {
    let project = SchemaProject::new();
    let builtin = project.home().join("postgres/17");
    std::fs::write(
        builtin.join("operator_families.json"),
        r#"[{"schema":"pg_catalog","name":"integer_ops","access_method":"btree",
            "operators":[[3,["pg_catalog","int4",false],["pg_catalog","int4",false],
                ["pg_catalog","="],null,null]],"functions":[]}]"#,
    )
    .unwrap();
    std::fs::write(
        builtin.join("pg_type.json"),
        r#"[
        {"schema":"pg_catalog","name":"int4","collatable":false},
        {"schema":"pg_catalog","name":"bool","collatable":false}
    ]"#,
    )
    .unwrap();
    std::fs::write(
        builtin.join("binary_op.json"),
        r#"{
            "=":[{"left":"int4","right":"int4","result":"bool","strict":true}],
            ">":[{"left":"int4","right":"int4","result":"bool","strict":true}],
            "<":[{"left":"int4","right":"int4","result":"bool","strict":true}]
        }"#,
    )
    .unwrap();
    std::fs::write(
        project.builtin_sql(),
        r#"
        CREATE TYPE public.old_type AS ENUM ('old');
        CREATE ACCESS METHOD first_am TYPE INDEX HANDLER idx;
        CREATE ACCESS METHOD "second.am" TYPE INDEX HANDLER idx;
        CREATE OPERATOR CLASS public.hidden FOR TYPE integer USING first_am AS STORAGE public.old_type;
        CREATE OPERATOR CLASS public.inherited FOR TYPE integer USING first_am AS STORAGE integer;
    "#,
    )
    .unwrap();
    let extensions = builtin.join("extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(
        extensions.join("family_probe--1.0.sql"),
        "CREATE OPERATOR FAMILY public.removed USING first_am;",
    )
    .unwrap();
    let mut request = project.rpc_request(r#"
        DROP TYPE public.old_type CASCADE;
        DROP EXTENSION family_probe CASCADE;
        CREATE TYPE public.key_type AS ENUM ('key');
        CREATE SCHEMA other;
        CREATE OPERATOR FAMILY public.shared USING first_am;
        CREATE OPERATOR FAMILY public.shared USING "second.am";
        CREATE OPERATOR FAMILY other.shared USING first_am;
        ALTER OPERATOR FAMILY public.shared USING first_am ADD
            OPERATOR 4 pg_catalog.> (integer,integer), OPERATOR 5 pg_catalog.= (integer,integer);
        ALTER OPERATOR FAMILY public.shared USING first_am DROP OPERATOR 5 (integer,integer);
        CREATE FUNCTION public.compare(integer,integer) RETURNS integer AS 'fixture' LANGUAGE C;
        CREATE OPERATOR CLASS public."A.B" DEFAULT FOR TYPE integer USING first_am FAMILY public.shared AS
            FUNCTION 1 public.compare(integer,integer), OPERATOR 2 pg_catalog.= (integer,integer) FOR ORDER BY pg_catalog.integer_ops;
        CREATE OPERATOR CLASS other."A.B" FOR TYPE integer USING first_am FAMILY public.shared AS
            OPERATOR 3 pg_catalog.< (integer,integer);
        CREATE OPERATOR CLASS public."A.B" FOR TYPE integer USING "second.am" AS STORAGE public.key_type;
    "#);
    request["environments"]["SQL_FUN_EXTENSIONS"] = ::serde_json::json!("family_probe@1.0");
    (project, request)
}

/// Check the complete family across classes and loose slots.
pub(crate) fn assert_family_members(result: &::serde_json::Value, populated: bool) {
    let members = result["definition"]["children"]["value"]
        .as_array()
        .unwrap();
    if populated {
        assert_eq!(
            result["dependencies"]["value"][0]["resource_id"], "access-method:first_am",
            "{result}"
        );
        assert!(
            result["dependents"]["value"]
                .as_array()
                .unwrap()
                .iter()
                .any(|edge| edge["resource_id"] == "operator-class:public.A%2EB:first_am")
        );
        assert_eq!(
            members.iter().map(|m| &m["number"]).collect::<Vec<_>>(),
            [2, 3, 4, 1],
            "{result}"
        );
        assert_eq!(
            members[0]["order_family"],
            "operator-family:pg_catalog.integer_ops:btree"
        );
        assert_eq!(members[3]["kind"], "Function");
        assert_eq!(
            members[3]["name"],
            ::serde_json::json!(["public", "compare"])
        );
    } else {
        assert_eq!(members.len(), 0, "{members:?}");
    }
}

/// Check ownership and retained slot metadata for the shared family fixture.
pub(crate) fn assert_operator_class_definition(result: &::serde_json::Value, numbers: &[i32]) {
    let definition = &result["definition"];
    assert_eq!(definition["kind"], "OperatorClass");
    let attrs = &definition["attributes"]["value"];
    assert_eq!(attrs["default"], numbers.len() == 2);
    assert_eq!(
        attrs["input_type"],
        ::serde_json::json!(["pg_catalog", "int4"])
    );
    let children = definition["children"]["value"].as_array().unwrap();
    assert_eq!(
        children
            .iter()
            .map(|child| &child["number"])
            .collect::<Vec<_>>(),
        numbers,
        "{result}"
    );
    if numbers.len() == 2 {
        assert_eq!(children[0]["kind"], "Operator");
        assert_eq!(
            children[0]["order_family"],
            "operator-family:pg_catalog.integer_ops:btree"
        );
        assert!(children[1]["order_family"].is_null());
        assert_eq!(children[1]["kind"], "Function");
        assert_eq!(
            children[1]["name"],
            ::serde_json::json!(["public", "compare"])
        );
    }
    if numbers.is_empty() {
        assert_eq!(
            attrs["storage"],
            ::serde_json::json!(["public", "key_type"])
        );
        assert_eq!(attrs["access_method"], "second.am");
    } else {
        assert!(attrs["storage"].is_null());
        assert_eq!(attrs["family"], "operator-family:public.shared:first_am");
        assert!(
            result["dependencies"]["value"]
                .as_array()
                .unwrap()
                .iter()
                .any(|edge| edge["resource_id"] == attrs["family"])
        );
    }
}

pub(crate) fn assert_materialized_view_metadata(result: &::serde_json::Value) {
    let definition = &result["definition"];
    assert_eq!(definition["kind"], "MaterializedView");
    let attributes = &definition["attributes"]["value"];
    assert_eq!(attributes["if_not_exists"], true);
    assert_eq!(
        attributes["access_method"]["resource_id"],
        "access-method:Store%2EA"
    );
    assert_eq!(attributes["owner"], "CURRENT_USER");
    assert_eq!(attributes["replica_identity"]["mode"], "default");
    assert_eq!(
        attributes["privilege_declarations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let children = &definition["children"]["value"];
    let columns = &children["columns"];
    assert_eq!(columns[0]["name"], "amount");
    assert_eq!(columns[1]["name"], "item_id");
    assert_eq!(
        columns[0]["sql_type"]["resource_id"],
        "type:pg_catalog.int4"
    );
    assert!(columns[0]["expression"].is_object());
    assert!(columns[0].get("default").is_none());
    assert!(children["query"].is_object());
    for (category, id) in [
        ("dependencies", "table:public.items"),
        ("dependents", "view:public.consumer"),
        ("dependents", "index:public.lookup"),
    ] {
        assert_eq!(result[category]["status"], "partial");
        assert!(
            result[category]["value"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["resource_id"] == id),
            "{result}"
        );
    }
}

pub(crate) fn materialized_view_request(
    create: &str,
    alter: &str,
) -> (SchemaProject, ::serde_json::Value) {
    let project = SchemaProject::new();
    std::fs::write(
        project.builtin_sql(),
        format!(
            r#"
        CREATE ACCESS METHOD "Store.A" TYPE TABLE HANDLER handler;
        CREATE TABLE public.items (id int4, quantity int4);
        {create};
        CREATE MATERIALIZED VIEW public.removed AS SELECT id FROM public.items;
        CREATE MATERIALIZED VIEW public.reused AS SELECT id FROM public.items;
    "#
        ),
    )
    .unwrap();
    let request = project.rpc_request(&format!(
        r#"
        {alter};
        GRANT SELECT ON public."item.summary" TO PUBLIC;
        CREATE VIEW public.consumer AS SELECT amount FROM public."item.summary";
        CREATE INDEX lookup ON public."item.summary" (amount);
        DROP MATERIALIZED VIEW public.removed;
        DROP MATERIALIZED VIEW public.reused;
        CREATE MATERIALIZED VIEW public.reused AS SELECT 1 AS replacement;
    "#
    ));
    (project, request)
}
