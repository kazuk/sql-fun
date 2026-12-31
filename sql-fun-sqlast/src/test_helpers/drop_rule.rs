use crate::{
    AstAndContextPair,
    ast::{Dialect, Statement},
    parse_statements,
    sem::AnalysisError,
    test_helpers::{owned_rules, ownership_test_layer, statements},
};

use crate::{
    context::{FrozenBaseContext, SchemaFileContext},
    names::FullName,
    sem::RuleIdentity,
};
pub(crate) const CREATE_AUDIT: &str =
    "CREATE RULE audit AS ON INSERT TO item_view DO INSTEAD NOTHING";
pub(crate) fn identity() -> RuleIdentity {
    RuleIdentity::new(&FullName::with_schema("public", "item_view"), "audit")
}

pub(crate) fn layer(base: &FrozenBaseContext) -> SchemaFileContext {
    statements::layer(base, std::path::Path::new("drop-rule.sql"))
}
pub(crate) fn statement(sql: &str) -> Statement {
    parse_statements(sql, Dialect::postgres())
        .next()
        .unwrap()
        .expect("valid test SQL")
}
pub(crate) fn apply(
    context: SchemaFileContext,
    sql: &str,
) -> Result<AstAndContextPair<SchemaFileContext>, AnalysisError> {
    statements::apply(context, sql, Dialect::postgres())
}
pub(crate) fn active_count(context: &FrozenBaseContext) -> usize {
    let target = FullName::with_schema("public", "item_view");
    owned_rules(&ownership_test_layer(context), &target).len()
}
