//! Explicit catalog fixtures for ownership semantics.

use crate::{
    PostgresDialect, StringSpan,
    ast::{StatementNode, TryFromWithTokens},
    context::{MutSourcePathWithSpan, ParseContext, SchemaFileContext},
    names::{FullName, SchemaName},
    sem::{
        AnalysisError, AstAndContextPair, OwnedObjectDefinition, PgBuiltInType, Role, SemAst,
        TypeReference,
    },
    test_helpers::{SynBuilder, TestParseContext, create_cache_context, schema_layer, source_span},
};

pub(crate) fn ownership_context() -> SchemaFileContext {
    let mut inventory = TestParseContext::default();
    inventory.set_search_path(&[SchemaName::from("public")]);
    for role in ["alice", "bob", "Quoted Owner"] {
        inventory.insert_role(&Role::from(role));
    }
    for reference in [
        PgBuiltInType::int4(),
        PgBuiltInType::int8(),
        PgBuiltInType::text(),
        TypeReference::from_master_type_name("internal"),
        TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", "cstring"), false),
    ] {
        inventory.setup_type(reference);
    }
    let mut context = schema_layer(std::path::Path::new("ownership.sql"), &inventory.freeze());
    context.set_source_path_with_span(&source_span());
    context
}

pub(crate) fn ownership_statement(sql: &str) -> Result<StatementNode, AnalysisError> {
    let Ok(tokens) = PostgresDialect::scan(sql) else {
        return AnalysisError::raise_unexpected_input("ownership test SQL tokenization");
    };
    StatementNode::try_from_with_tokens(&SynBuilder::new().parse(sql), &tokens)
}
pub(crate) fn apply_ownership_sql<C: ParseContext>(
    context: C,
    sql: &str,
) -> Result<AstAndContextPair<C>, AnalysisError> {
    SemAst::apply_ast_node(
        &ownership_statement(sql)?,
        context,
        &mut create_cache_context(),
    )
}

pub(crate) fn apply_located_ownership_sql(
    mut context: SchemaFileContext,
    source: &str,
    statement: &str,
) -> Result<SchemaFileContext, AnalysisError> {
    let offset = source.find(statement).expect("statement in source file");
    context.set_statement_span(StringSpan::new(offset, statement.len()));
    Ok(apply_ownership_sql(context, statement)?.into_context())
}

pub(crate) fn known_owner_count(definitions: &[OwnedObjectDefinition]) -> usize {
    let mut count = 0;
    for definition in definitions {
        if definition.owner().is_some() {
            count += 1;
        }
    }
    count
}
