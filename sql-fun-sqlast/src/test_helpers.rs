//! test helper types
#![cfg(test)]

mod alter_column_type;
mod alter_index;
mod alter_syntax;
#[cfg(feature = "sqlite")]
mod alter_table;
mod analysis_cache;
mod analysis_lifecycle;
mod ast_query;
mod between;
mod builtin_functions;
mod call_arguments;
mod case_parameters;
mod cast_catalog;
mod cast_layers;
mod checks;
mod coalesce;
mod collate;
mod column_attributes;
#[cfg(feature = "sqlite")]
mod column_definition;
mod column_rename;
mod common_types;
mod composite_domains;
mod conflict_masters;
mod conversion;
mod counted_root;
mod data_source_table;
mod declaration_collation;
mod delete;
mod delete_sql_driven;
mod delete_versions;
mod deparse;
mod deparse_constraints;
mod deparse_lexical;
mod deparse_statements;
mod deprecated_lint;
mod distinct;
mod document_merge;
mod domain_casts;
mod drop_rule;
mod drop_rule_syntax;
mod drop_syntax;
mod drop_trigger;
#[cfg(feature = "sqlite")]
mod drop_trigger_sqlite;
mod drop_trigger_syntax;
mod dynamic_types;
mod event_trigger;
mod foreign_keys;
mod freeze;
mod function_overloads;
mod function_syntax;
mod grouping;
pub(super) mod heavy;
mod index_layers;
mod indirection;
mod insert;
mod insert_join_and_key_semantics;
mod insert_views;
mod language;
mod membership;
mod merge_assignments;
mod merge_statements;
mod merge_views;
mod name_builders;
mod name_identity;
mod notify;
mod oid_alias;
mod operator_layers;
mod operator_names;
mod ownership;
mod parameter_calls;
mod pattern;
mod postgres_ast;
mod public_analysis;
mod quantified;
mod quantified_all;
mod quantified_any;
mod query;
mod query_access;
mod query_array_subquery;
mod query_source_namespace;
mod query_whole_rows;
mod rows_from;
mod rule;
mod sampling;
mod scalar_catalog;
mod schema_content_hash;
mod schema_creation;
mod search_path;
#[cfg(feature = "sqlite")]
mod selected_metadata;
mod serial;
mod set_operations;
mod source_syntax;
#[cfg(feature = "sqlite")]
mod sqlite_from_groups;
#[cfg(feature = "sqlite")]
mod sqlite_names;
#[cfg(all(feature = "sqlite", feature = "workaround_turso_9791"))]
mod sqlite_retention;
#[cfg(feature = "sqlite")]
#[expect(missing_docs)]
mod sqlite_syn_builder;
mod stack_regressions;
mod statements;
mod structural;
mod syn_builder;
mod table_clone;
mod table_rename;
mod test_parse_context;
mod trigger;
mod truth_test;
mod type_catalog;
mod type_hint;
mod type_syntax;
mod unqualified_tables;
mod update;
mod update_assignments;
mod wildcard;
mod wildcard_rows_source;

#[cfg(feature = "sqlite")]
pub(crate) use self::{
    alter_column_type::sqlite_context as alter_column_type_sqlite_context,
    alter_table::sqlite_drop_index_context, ast_query::sqlite as ast_query_sqlite,
    ast_query::sqlite_expression,
    case_parameters::sqlite_context as case_parameters_sqlite_context,
};
pub(crate) use self::{
    alter_column_type::{context as alter_column_type_context, declared_default, with_default},
    alter_index::{
        alter, catalog as alter_index_catalog, child as alter_index_child, deduplicate, fillfactor,
        index as alter_index_index, index_name, named_fillfactor, rename_without_delivery, scale,
        seed as alter_index_seed, statement as alter_index_statement,
    },
    alter_syntax::{default_statement, owner},
    analysis_cache::{analyze as analysis_cache_analyze, assert_equivalent, base},
    analysis_lifecycle::{
        analyze_inference, inference_nodes, missing_functions, report_missing_functions,
    },
    ast_query::{
        AnalysisFixture, postgres as ast_query_postgres,
        postgres_expression as ast_query_postgres_expression, postgres_syntax_rejected,
    },
    between::{
        comparison_argument_types, comparison_bindings, context as between_context,
        expression as between_expression, mixed_bounds_context, schema as between_schema,
    },
    builtin_functions::functions_with_scalar_and_output_overloads,
    call_arguments::{call as call_arguments_call, resolve as call_arguments_resolve},
    case_parameters::context as case_parameters_context,
    cast_catalog::{analyze_with_nullable_assignment, cast_catalog, function_cast},
    cast_layers::{cast_layer, named_type, register, register_function},
    checks::{apply as checks_apply, context as checks_context, postgres_column, table_columns},
    coalesce::context as coalesce_context,
    collate::{
        context as collate_context, expression as collate_expression, query as collate_query,
    },
    column_attributes::{
        apply as column_attributes_apply, assert_select_nullability,
        child as column_attributes_child, column, context as column_attributes_context,
        generation_dependency_context, seed, table_name, virtual_column_context,
    },
    column_rename::{bound_columns, child, name, schema, whole_row_columns},
    common_types::{
        assignment_context, context as common_types_context, domain_context, inspection_context,
        protocol_candidates,
    },
    composite_domains::{
        context as composite_domains_context, owned_domain,
        reference as composite_domains_reference,
    },
    conflict_masters::{Masters, base_without_masters, collation_removal_context},
    conversion::context as conversion_context,
    counted_root::counted_root,
    data_source_table::{
        analyze as data_source_table_analyze, assert_problem as data_source_table_assert_problem,
    },
    declaration_collation::context as declaration_collation_context,
    delete::{
        analyze as delete_analyze, catalog as delete_catalog, catalog_with_text_integer_cast,
        resolve as delete_resolve,
    },
    delete_sql_driven::context as delete_sql_driven_context,
    delete_versions::catalog_for_version,
    deparse::{render, statement},
    deparse_constraints::constraint,
    deparse_statements::assert_native_deparse_round_trip,
    deprecated_lint::{
        analyze as deprecated_lint_analyze, configuration, duplicate_targets, target,
    },
    distinct::{context as distinct_context, schema as distinct_schema},
    document_merge::catalog as document_merge_catalog,
    domain_casts::{context as domain_casts_context, domain, operators, reference},
    drop_rule::{
        CREATE_AUDIT, active_count, apply as drop_rule_apply, identity, layer as drop_rule_layer,
        statement as drop_rule_statement,
    },
    drop_rule_syntax::drop_rule as drop_rule_syntax_drop_rule,
    drop_syntax::postgres_drop_syntax,
    drop_trigger::{
        CREATE_AUDIT as DROP_TRIGGER_CREATE_AUDIT, active_count as drop_trigger_active_count,
        apply as drop_trigger_apply, identity as drop_trigger_identity,
        layer as drop_trigger_layer, statement as drop_trigger_statement,
    },
    drop_trigger_syntax::drop_trigger as drop_trigger_syntax_drop_trigger,
    dynamic_types::record,
    event_trigger::catalog as event_trigger_catalog,
    foreign_keys::{
        Declaration, apply as foreign_keys_apply, bind, child as foreign_keys_child,
        context as foreign_keys_context, inline, name as foreign_keys_name, parents,
        postgres_column_constraint, postgres_constraint, postgres_table_constraint, reversed_path,
        synthetic_primary_constraint,
    },
    freeze::{
        add_primary_key, attach_local_source, empty_base, table_with_id, table_with_key_candidates,
    },
    function_overloads::{
        analyze as function_overloads_analyze, analyze_compatible, analyze_variadic_any,
        analyze_vector,
    },
    function_syntax::{call, parameter},
    grouping::groupings,
    index_layers::{
        aliased_index_keys, analyze_index_elements, apply_index, expression_index_key, index,
        index_statement, layer as index_layers_layer,
    },
    indirection::{
        context as indirection_context, schema as indirection_schema, serialized_parameter_domains,
    },
    insert::{analyze as insert_analyze, catalog as insert_catalog, modifier_analysis},
    insert_join_and_key_semantics::analyze_keyed,
    insert_views::analyze as insert_views_analyze,
    language::{catalog as language_catalog, graph, routine},
    membership::{
        composite_schema, context as membership_context, expression as membership_expression,
        schema as membership_schema,
    },
    merge_assignments::{array_catalog, assert_rejected, assignment_catalog, strict_catalog},
    merge_statements::statement as merge_statements_statement,
    merge_views::{
        all_columns, automatic_support, column_definition as merge_views_column_definition,
        columns, install_view, trigger_support, view_catalog,
    },
    name_identity::{apply_sql, assert_definition, context as name_identity_context, declare},
    notify::postgres_notify_syntax,
    oid_alias::catalog as oid_alias_catalog,
    operator_layers::{assert_returns, operator_layer},
    operator_names::{
        addition_context, analyze as operator_names_analyze, lookup_context, malformed_names,
        parsed_name,
    },
    ownership::{
        apply_located_ownership_sql, apply_ownership_sql, installed_transform, known_owner_count,
        ownership_context, ownership_statement,
    },
    parameter_calls::{comparison, numeric_array_comparison},
    pattern::{
        context as pattern_context, expression as pattern_expression, query as pattern_query,
    },
    postgres_ast::{assert_postgres_structure, postgres_expression, postgres_node},
    public_analysis::{
        analyze as public_analysis_analyze, context as public_analysis_context,
        statement as public_analysis_statement,
    },
    quantified::{
        coercion_context as quantified_coercion_context, context as quantified_context, domains,
    },
    quantified_all::schema as quantified_all_schema,
    quantified_any::schema as quantified_any_schema,
    query::{
        catalog, column_scope_query, document_expression, expression, grouping_table_context,
        output_index, output_type, query, resolve, source_namespace_statement,
        source_namespace_statement_at_version, table_function_query,
    },
    query_access::{
        analyze as query_access_analyze, analyze_diagnosed, analyze_in, analyze_preserving_output,
        object_context,
    },
    query_array_subquery::{composite_query, composite_query_with_catalog, reports_width_problem},
    query_source_namespace::{SourceFailures, TableBindings, result_columns},
    query_whole_rows::{
        alias_query, assert_catalog_view_field, assert_problem, catalog_query, row_levels,
        view_query,
    },
    rows_from::{deferred_returns_context, legacy_element, parameter_bindings, source},
    rule::{
        add_table, add_table_column, apply as rule_apply, catalog as rule_catalog, catalog_version,
        layer, postgres_rule_syntax, rule,
    },
    sampling::{
        context as sampling_context, handler, query as sampling_query, schema_context, sources,
        with_views,
    },
    scalar_catalog::{scalar_catalog, schema_from_base},
    schema_content_hash::{base_with_public_schema, schema_file},
    schema_creation::{
        analyze_alter, apply, child as schema_creation_child, mapping_context, postgres,
        with_mapping_dictionaries,
    },
    search_path::{catalog_with_search_path, search_path},
    serial::{
        assert_view_sequence_cascade, context as serial_context, register_nextval, sequence_targets,
    },
    set_operations::{
        analyze as set_operations_analyze, composite_context, context as set_operations_context,
    },
    source_syntax::{function, inner_join, relation, subselect},
    stack_regressions::{assert_result, query as stack_regressions_query},
    statements::{
        apply as statements_apply, foreign_schema, layer as statements_layer, query_in_context,
        query_postgres, resolve_cursor, resolve_postgres, schema_postgres,
    },
    structural::record as structural_record,
    table_clone::table_with_primary_key,
    table_rename::{
        assert_select, child as table_rename_child, conflicting_layer,
        context as table_rename_context, name as table_rename_name, table_layer,
    },
    trigger::{
        apply as trigger_apply, bound_sources, catalog as trigger_catalog, layer as trigger_layer,
        resolve as trigger_resolve, trigger,
    },
    truth_test::{bool_domain, context as truth_test_context, schema as truth_test_schema},
    type_catalog::TypeCatalog,
    type_hint::{
        analyze as type_hint_analyze, context as type_hint_context, layer as type_hint_layer,
    },
    type_syntax::build_string_node_list_opt,
    unqualified_tables::set_search_path,
    update::{analyze as update_analyze, catalog as update_catalog},
    update_assignments::catalog as update_assignments_catalog,
    wildcard::{
        ResultShapeAssertions, RetainedColumnsAssertions, WildcardGroupsAssertions,
        catalog as wildcard_catalog, expansions, rewritten, rows_catalog,
        statement as wildcard_statement,
    },
    wildcard_rows_source::{assert_parses, invocation, layout, rendered},
};
#[cfg(test)]
pub(crate) use self::{cast_catalog::RoutineReferences, cast_catalog::assert_same_cast_structure};
#[cfg(feature = "sqlite")]
pub(crate) use self::{
    coalesce::sqlite_context as coalesce_sqlite_context,
    column_definition::create_table_statement,
    column_definition::parse_create_table,
    column_definition::setup_context,
    column_rename::sqlite,
    column_rename::sqlite_schema,
    delete::sqlite_accepts as delete_sqlite_accepts,
    deparse_lexical::declared_types,
    deparse_lexical::sqlite_statement,
    drop_trigger_sqlite::CREATE_AUDIT as DROP_TRIGGER_SQLITE_CREATE_AUDIT,
    drop_trigger_sqlite::active_count as drop_trigger_sqlite_active_count,
    drop_trigger_sqlite::apply as drop_trigger_sqlite_apply,
    drop_trigger_sqlite::identity as drop_trigger_sqlite_identity,
    drop_trigger_sqlite::layer as drop_trigger_sqlite_layer,
    drop_trigger_sqlite::statement as drop_trigger_sqlite_statement,
    drop_trigger_sqlite::table_trigger_count as drop_trigger_sqlite_table_trigger_count,
    foreign_keys::apply_sqlite as foreign_keys_apply_sqlite,
    foreign_keys::sqlite_column_constraint,
    foreign_keys::sqlite_context as foreign_keys_sqlite_context,
    insert_views::sqlite_oracle as insert_views_sqlite_oracle,
    schema_creation::apply_sqlite,
    schema_creation::sqlite_accepts,
    schema_creation::sqlite_context,
    selected_metadata::{
        assert_selected_metadata, context_over_catalog, selected_metadata, sqlite_compatible_engine,
    },
    sqlite_from_groups::analyze,
    sqlite_names::assert_bracket_name,
};
#[cfg(feature = "sqlite")]
pub(crate) use self::{
    distinct::context_for as distinct_context_for, membership::context_for,
    query_access::context as query_access_context, trigger::add_tables,
};
#[cfg(all(feature = "sqlite", feature = "workaround_turso_9791"))]
pub(crate) use self::{
    sqlite_retention::query_rows, sqlite_retention::render as sqlite_retention_render,
    sqlite_retention::script_rows,
};
#[cfg(feature = "sqlite")]
pub use self::{
    sqlite_syn_builder::SqliteArrayTypeGate, sqlite_syn_builder::SqliteSynBuilder,
    sqlite_syn_builder::sqlite_syn,
};
pub use self::{
    syn_builder::SynBuilder,
    test_parse_context::{TestParseContext, test_context},
};
#[cfg(feature = "sqlite")]
pub(crate) use self::{
    table_rename::apply_sqlite as table_rename_apply_sqlite,
    table_rename::sqlite_context as table_rename_sqlite_context, trigger::sqlite_oracle,
    update::sqlite_accepts as update_sqlite_accepts,
};

use crate::{
    CacheContext, StringSpan,
    catalog_objects::{RelationDependencies, Rule, Trigger},
    context::{
        BaseParseContext, ExtensionInfoRead, FrozenBaseContext, ParseContext, SchemaFileContext,
        dependency::DependencyIdentity,
    },
    names::{ColumnName, FullName, TableName},
    sem::{
        FunctionParam, OverloadVariant, RuleIdentity, ScalarConstExpr, SemScalarExpr,
        SourcePathWithSpan, TypeReference,
    },
};
use std::path::PathBuf;

/// Create independent cache state for a test-owned analysis base.
pub(crate) fn create_cache_context() -> CacheContext {
    CacheContext::new()
}

/// setup default function overload for test
pub fn setup_function_overload() -> (TypeReference, OverloadVariant) {
    let int4 = TypeReference::from_master_type_name("int4");
    let output_param =
        FunctionParam::new_output_param(&Some(String::from("val")), &Some(int4.clone()));
    let overload = OverloadVariant::new(&None, &vec![output_param], false, false);
    (int4, overload)
}

/// default SourcePathWithSpan
#[rstest::fixture]
pub fn source_span() -> SourcePathWithSpan {
    let source_one = PathBuf::from("source_one.sql");
    SourcePathWithSpan::new(&source_one, &StringSpan::new(0, 0))
}

/// semantic value builder for unit tests
pub struct SemValueBuilder {}

/// new semantic value builder
#[rstest::fixture]
pub fn sem_builder() -> SemValueBuilder {
    SemValueBuilder {}
}

impl SemValueBuilder {
    /// create TableName value
    pub fn table_name(&self, local_name: &str) -> TableName {
        TableName::from(FullName::from_local_name(local_name))
    }

    /// create column_name value
    pub fn column_name(&self, column_name: &str) -> ColumnName {
        ColumnName::from(column_name)
    }

    /// create constraint int expression
    pub fn const_int_expr(&self, value: i32) -> SemScalarExpr {
        SemScalarExpr::Const(ScalarConstExpr::Integer(value))
    }
}

/// Run a regression on an explicit default-sized stack, independent of Cargo's
/// `RUST_MIN_STACK`. Panics retain their original payload on the test thread.
pub fn on_small_stack<T: Send>(operation: impl FnOnce() -> T + Send) -> T {
    on_stack(2 * 1024 * 1024, operation)
}

fn on_stack<T: Send>(stack_size: usize, operation: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("small-stack-analysis".to_owned())
            .stack_size(stack_size)
            .spawn_scoped(scope, operation)
            .expect("small-stack worker");
        match worker.join() {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// Isolate an abort-prone regression, then run its body on an explicit stack.
pub fn small_stack_regression(stack_size: usize, operation: impl FnOnce() + Send) {
    let thread = std::thread::current();
    let name = thread.name().expect("named test thread");
    if std::env::var("SQL_FUN_SMALL_STACK_TEST").as_deref() == Ok(name) {
        on_stack(stack_size, operation);
    } else {
        let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", name, "--nocapture"])
            .env("SQL_FUN_SMALL_STACK_TEST", name)
            .env("RUST_LOG", "error")
            .output()
            .expect("isolated small-stack regression");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "small-stack regression {name} failed: {}\n{}",
            stdout,
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

/// Create a lightweight schema layer with the explicitly selected PostgreSQL test environment.
/// The supplied base contributes catalog data only.
pub(crate) fn schema_layer(path: &std::path::Path, base: &FrozenBaseContext) -> SchemaFileContext {
    let environment = TestParseContext::default();
    SchemaFileContext::new(
        path,
        base,
        environment.get_args(),
        environment.as_catalog().metadata(),
    )
}

#[rstest::fixture]
pub(crate) fn context_args() -> ::sql_fun_core::SqlFunArgs {
    <::sql_fun_core::SqlFunArgs as ::clap::Parser>::try_parse_from(vec![
        "sqlfun",
        "--metadata-file",
        "sql_fun.metadata.toml",
        "--sql-fun-home",
        env!("SQL_FUN_HOME"),
    ])
    .unwrap()
}

use crate::syn::Constraint;

pub(crate) fn constr_not_null() -> Constraint {
    SynBuilder::new().constraint_not_null()
}

pub(crate) fn constr_null() -> Constraint {
    SynBuilder::new().constraint_null()
}

pub(crate) fn constr_default() -> Constraint {
    SynBuilder::new().constraint_default()
}

pub(crate) fn constr_identity() -> Constraint {
    SynBuilder::new().constraint_identity("d")
}

pub(crate) fn constr_generated() -> Constraint {
    SynBuilder::new().constraint_generated("s")
}

pub(crate) fn constr_check() -> Constraint {
    SynBuilder::new().constraint_check()
}

pub(crate) fn constr_primary() -> Constraint {
    SynBuilder::new().constraint_primary_key()
}

pub(crate) fn constr_unique() -> Constraint {
    SynBuilder::new().constraint_unique()
}

pub(crate) fn constr_exclusion() -> Constraint {
    SynBuilder::new().constraint_exclusion()
}

pub(crate) fn constr_foreign() -> Constraint {
    SynBuilder::new().constraint_foreign()
}

pub(crate) fn constr_attr_deferrable() -> Constraint {
    SynBuilder::new().constraint_attr_deferrable()
}

pub(crate) fn constr_attr_not_deferrable() -> Constraint {
    SynBuilder::new().constraint_attr_not_deferrable()
}

pub(crate) fn constr_attr_deferred() -> Constraint {
    SynBuilder::new().constraint_attr_deferred()
}

pub(crate) fn constr_attr_immediate() -> Constraint {
    SynBuilder::new().constraint_attr_immediate()
}

/// Resolve a fixture's installed extension to its dependency identity.
pub(crate) fn extension_identity(
    context: &impl ExtensionInfoRead,
    name: &str,
) -> DependencyIdentity {
    DependencyIdentity::Extension(
        context
            .extension_definition(name)
            .expect("fixture extension")
            .id(),
    )
}

pub(crate) fn owned_rules<'a>(context: &'a impl ParseContext, name: &FullName) -> Vec<&'a Rule> {
    let definitions = if let Some(table) = context.get_table_impl(name) {
        table.owned_rules(context)
    } else if let Some(view) = context.get_view_impl(name) {
        view.owned_rules(context)
    } else {
        context
            .foreign_table(name)
            .expect("relation")
            .owned_rules(context)
    };
    definitions.expect("rules ownership")
}

pub(crate) fn owned_triggers<'a>(
    context: &'a impl ParseContext,
    name: &FullName,
) -> Vec<&'a Trigger> {
    let definitions = if let Some(table) = context.get_table_impl(name) {
        table.owned_triggers(context)
    } else if let Some(view) = context.get_view_impl(name) {
        view.owned_triggers(context)
    } else {
        context
            .foreign_table(name)
            .expect("relation")
            .owned_triggers(context)
    };
    definitions.expect("triggers ownership")
}

pub(crate) fn trigger_names(context: &impl ParseContext, name: &FullName) -> Vec<FullName> {
    owned_triggers(context, name)
        .into_iter()
        .map(|trigger| trigger.identity().name().clone())
        .collect()
}

pub(crate) fn rule_identities(context: &impl ParseContext, name: &FullName) -> Vec<RuleIdentity> {
    owned_rules(context, name)
        .into_iter()
        .map(|rule| rule.identity().clone())
        .collect()
}

pub(crate) fn ownership_test_layer(base: &FrozenBaseContext) -> SchemaFileContext {
    statements::layer(base, std::path::Path::new("ownership.sql"))
}
