pub(crate) use crate::test_helpers::drop_trigger::layer;
use crate::{
    AstAndContextPair,
    ast::{Dialect, Statement},
    parse_statements,
    sem::AnalysisError,
    test_helpers::{owned_triggers, ownership_test_layer, statements},
};

use crate::{
    context::{FrozenBaseContext, SchemaFileContext},
    names::FullName,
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
    owned_triggers(&ownership_test_layer(context), &target).len()
}
pub(crate) fn active_count(context: &FrozenBaseContext) -> usize {
    let target = FullName::with_schema("main", "item_view");
    owned_triggers(&ownership_test_layer(context), &target).len()
}
