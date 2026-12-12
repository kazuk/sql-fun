use crate::{
    ast::ObjectKind,
    context::{
        BaseParseContext, MutSourcePathWithSpan, ParseContext, SchemaFileContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    names::FullName,
    sem::{AnalysisError, OwnershipIdentity, PgBuiltInType, TypeReference},
    test_helpers::{TestParseContext, ownership::apply_ownership_sql, schema_layer, source_span},
};

pub(crate) fn catalog() -> Result<SchemaFileContext, AnalysisError> {
    let mut inventory = TestParseContext::default();
    for name in ["language_handler", "internal", "oid", "void"] {
        inventory.setup_type(TypeReference::from_full_name(FullName::with_schema(
            "pg_catalog",
            name,
        )));
    }
    inventory.setup_type(PgBuiltInType::int4());
    let mut context = schema_layer(std::path::Path::new("language.sql"), &inventory.freeze());
    context.set_source_path_with_span(&source_span());
    for sql in [
        "CREATE EXTENSION lang_owner",
        "CREATE EXTENSION routine_owner",
        "CREATE FUNCTION public.first() RETURNS language_handler LANGUAGE c AS 'symbol'",
        "CREATE FUNCTION public.second() RETURNS language_handler LANGUAGE c AS 'symbol'",
        "CREATE FUNCTION public.inline_a(internal) RETURNS void LANGUAGE c AS 'symbol'",
        "CREATE FUNCTION public.inline_b(internal) RETURNS void LANGUAGE c AS 'symbol'",
        "CREATE FUNCTION public.validator_a(oid) RETURNS void LANGUAGE c AS 'symbol'",
        "CREATE FUNCTION public.validator_b(oid) RETURNS void LANGUAGE c AS 'symbol'",
        "CREATE TRUSTED LANGUAGE sample HANDLER public.first INLINE public.inline_a VALIDATOR public.validator_a",
        "CREATE LANGUAGE another HANDLER public.first",
        "ALTER EXTENSION lang_owner ADD LANGUAGE sample",
        "ALTER LANGUAGE sample OWNER TO SESSION_USER",
        "CREATE FUNCTION public.run() RETURNS integer LANGUAGE sample AS 'body'",
        "CREATE FUNCTION public.run(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        "ALTER EXTENSION routine_owner ADD FUNCTION public.run()",
        "ALTER FUNCTION public.run() OWNER TO SESSION_USER",
        "CREATE PROCEDURE public.invoke() LANGUAGE sample AS 'body'",
        "ALTER EXTENSION routine_owner ADD PROCEDURE public.invoke()",
    ] {
        context = apply_ownership_sql(context, sql)?.into_context();
    }
    Ok(context)
}

pub(crate) fn routine(
    kind: ObjectKind,
    name: &str,
    arguments: &[Option<TypeReference>],
) -> OwnershipIdentity {
    OwnershipIdentity::with_arguments(kind, &FullName::with_schema("public", name), arguments)
}

pub(crate) fn graph(
    context: &impl BaseParseContext,
    nodes: &[DependencyIdentity],
) -> Vec<(Vec<DependencyEdge>, Vec<DependencyEdge>)> {
    nodes
        .iter()
        .map(|node| {
            (
                context.direct_dependencies(node),
                context.direct_dependents(node),
            )
        })
        .collect()
}
