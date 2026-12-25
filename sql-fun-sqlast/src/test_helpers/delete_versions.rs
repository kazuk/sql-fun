use crate::{
    ast::Dialect,
    test_helpers::{TestParseContext, delete::catalog},
};

pub(crate) fn catalog_for_version(version: &str) -> TestParseContext {
    let metadata = ::serde_json::from_value(::serde_json::json!({
        "engine": "postgres", "dialect": "postgres", "version": version, "search_path": ["public"]
    }))
    .unwrap();
    catalog(Dialect::postgres()).with_metadata(&metadata)
}
