pub(crate) use crate::test_helpers::drop_trigger::layer;
use crate::{
    AstAndContextPair,
    ast::{Dialect, Statement},
    context::BaseParseContext as _,
    parse_statements,
    sem::AnalysisError,
    test_helpers::statements,
};

use crate::{
    context::{FrozenBaseContext, SchemaFileContext},
    names::{FullName, TableName, ViewName},
    sem::TriggerIdentity,
};
pub(crate) const CREATE_AUDIT: &str =
    "CREATE TRIGGER audit INSTEAD OF INSERT ON item_view BEGIN SELECT 1; END";
pub(crate) fn identity() -> TriggerIdentity {
    TriggerIdentity::sqlite(&FullName::with_schema("main", "audit"))
}

pub(crate) fn statement(sql: &str) -> Statement {
    parse_statements(sql, Dialect::sqlite())
        .next()
        .unwrap()
        .expect("valid test SQL")
}
pub(crate) fn apply(
    context: SchemaFileContext,
    sql: &str,
) -> Result<AstAndContextPair<SchemaFileContext>, AnalysisError> {
    statements::apply(context, sql, Dialect::sqlite())
}
pub(crate) fn table_trigger_count(context: &FrozenBaseContext, schema: &str) -> usize {
    let target = FullName::with_schema(schema, "items");
    context
        .get_table(&TableName::from(target.clone()))
        .unwrap()
        .triggers()
        .resolve(context, &target)
        .len()
}
pub(crate) fn active_count(context: &FrozenBaseContext) -> usize {
    let target = FullName::with_schema("main", "item_view");
    context
        .get_view(&ViewName::from_full_name(&target))
        .unwrap()
        .triggers()
        .unwrap()
        .resolve(context, &target)
        .len()
}
