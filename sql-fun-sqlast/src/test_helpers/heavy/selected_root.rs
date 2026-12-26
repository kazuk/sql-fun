use crate::context::{BaseContext, FrozenBaseContext};
use ::sql_fun_core::{SqlFunArgs, SqlFunMetadataCollection};
use std::path::Path;

/// Load real builtin metadata per call to verify the selected analysis environment.
/// Initialization is repeated in every independent test process.
pub(crate) fn selected_root() -> Result<FrozenBaseContext, Box<dyn std::error::Error>> {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/selected-postgres.toml");
    let mut metadata = SqlFunMetadataCollection::load_from(fixture)?;
    let selected = metadata.remove("analytics").expect("selected metadata");
    let args = <SqlFunArgs as ::clap::Parser>::try_parse_from([
        "sqlfun",
        "--metadata-file",
        "this-metadata-file-does-not-exist.toml",
        "--sql-fun-home",
        env!("SQL_FUN_HOME"),
        "--postgres-version",
        "17",
    ])?;
    Ok(BaseContext::new(&args, &selected)?.into())
}

/// Load one shipped catalog to check version-specific builtin identities.
/// Each nextest case pays for one full base initialization.
pub(crate) fn postgres_root(
    version: &str,
) -> Result<FrozenBaseContext, Box<dyn std::error::Error>> {
    let args = <SqlFunArgs as ::clap::Parser>::try_parse_from([
        "sqlfun",
        "--sql-fun-home",
        env!("SQL_FUN_HOME"),
        "--postgres-version",
        version,
    ])?;
    let metadata = serde_json::from_value(serde_json::json!({
        "engine": "PostgreSQL", "dialect": "postgres", "version": version,
        "search_path": ["public", "pg_catalog"]
    }))?;
    Ok(BaseContext::new(&args, &metadata)?.into())
}

/// Load the shipped type and operator declarations with selected family rows.
/// Each call builds a fresh catalog so the real loader binds the fixture.
pub(crate) fn selected_families(
    rows: &str,
) -> Result<FrozenBaseContext, Box<dyn std::error::Error>> {
    let directory = ::tempfile::tempdir()?;
    let source = Path::new(env!("SQL_FUN_HOME")).join("postgres/18");
    for file in std::fs::read_dir(source)? {
        let file = file?;
        if file.file_type()?.is_file() && file.file_name() != "operator_families.json" {
            std::fs::copy(file.path(), directory.path().join(file.file_name()))?;
        }
    }
    std::fs::write(directory.path().join("operator_families.json"), rows)?;
    let args = SqlFunArgs::builder(&std::collections::HashMap::new())?
        .builtin_schema_dir(directory.path())
        .build()?;
    let metadata = serde_json::from_value(serde_json::json!({
        "engine": "PostgreSQL", "dialect": "postgres", "version": "18",
        "search_path": ["public", "pg_catalog"]
    }))?;
    Ok(BaseContext::new(&args, &metadata)?.into())
}
