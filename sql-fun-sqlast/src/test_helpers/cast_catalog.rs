use crate::{
    ast::Dialect,
    context::CastInfoRead,
    parse_statements,
    sem::{CastContext, CastDefinition, PgBuiltInType, SemAst},
    test_helpers::{
        create_cache_context,
        scalar_catalog::{items_catalog, schema_from_base},
    },
};
use std::path::Path;

pub(crate) fn cast_catalog(
    context: &str,
    preferred: Option<bool>,
) -> Result<::tempfile::NamedTempFile, Box<dyn std::error::Error>> {
    let mut record = ::serde_json::json!({"func": "0", "method": "b", "context": context});
    if let Some(preferred) = preferred {
        record["is_prefferd"] = ::serde_json::json!(preferred);
    }
    let file = ::tempfile::NamedTempFile::new()?;
    ::serde_json::to_writer(
        file.as_file(),
        &::serde_json::json!({"source": {"target": record}}),
    )?;
    Ok(file)
}

pub(crate) fn analyze_with_nullable_assignment(sql: &str) -> SemAst {
    let dialect = Dialect::postgres();
    let base = items_catalog(dialect, Some(true));
    let mut context = schema_from_base(base, Path::new("assignment.sql"));
    let source = PgBuiltInType::int4();
    let target = PgBuiltInType::text();
    context.set_test_cast(
        &source,
        &target,
        CastDefinition::new(CastContext::assignment()).with_nullable_result(),
    );
    assert!(context.get_implicit_cast(&source, &target).is_none());
    let statement = parse_statements(sql, dialect).next().unwrap().unwrap();
    let mut cache = create_cache_context();
    let result =
        SemAst::from_ast_node(&statement.into_test_node(), &mut context, &mut cache).unwrap();
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    result
}
