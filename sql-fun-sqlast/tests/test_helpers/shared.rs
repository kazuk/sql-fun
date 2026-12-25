//! Shared support compiled into the root of each integration-test crate.
// Each binary uses a subset of these helpers.
#![allow(dead_code, unused_imports)]

mod cache_context;
mod common_ast_deparse;
mod common_ast_mutation;
pub(super) mod heavy;
mod qualified_columns;
mod schema_context_chain;
mod schema_file_loading;

#[cfg(feature = "sqlite")]
pub(crate) use self::schema_file_loading::is_sqlite_syntax;
#[cfg(feature = "sqlite")]
pub(crate) use self::schema_file_loading::load_sqlite;
pub(crate) use self::{
    cache_context::create_cache_context,
    common_ast_deparse::{
        Carrier, assert_cte_attributes, assert_parameter_slots, parse_owned, query_definition,
        source_sql,
    },
    common_ast_mutation::{
        cte_names, parse_statement, query_definition as common_ast_mutation_query_definition,
        recursive_definition,
    },
    qualified_columns::assert_problem_code,
    schema_context_chain::{
        EXTENSION_A, EXTENSION_B, assert_missing_domain_base, assert_missing_relation,
        assert_primary_key, assert_query_type, assert_table_exists, assert_type_exists,
        dependent_dump, extension_sources, load_layer, load_schema, query, schema_builder,
    },
    schema_file_loading::{
        SchemaFileLoader, assert_fatal_file_leaves_base_reusable,
        assert_loaded_schema_and_provenance, assert_recoverable_problem_is_per_file,
        is_postgres_syntax, load_postgres, write_schema_file,
    },
};
