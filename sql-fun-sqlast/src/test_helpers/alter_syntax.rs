//! Parser-built ALTER fixtures converted to common syntax before analysis.
use crate::{
    ast::{AlterRelation, TryFromWithTokens},
    names::FullName,
    sem::AnalysisError,
    syn::{AliasOpt, AlterTableCmd, NodeInner, ObjectType},
    test_helpers::SynBuilder,
};
use ::sql_fun_core::IVec;

pub(crate) fn owner() -> Result<AlterRelation, AnalysisError> {
    statement(SynBuilder::new().alter_table_cmd_change_owner("bob"))
}

pub(crate) fn default_statement() -> Result<AlterRelation, AnalysisError> {
    let builder = SynBuilder::new();
    statement(builder.alter_table_cmd_set_column_default(
        "col1",
        NodeInner::AConst(builder.const_int4(10)).into(),
    ))
}

fn statement(command: AlterTableCmd) -> Result<AlterRelation, AnalysisError> {
    let builder = SynBuilder::new();
    let relation = builder.range_var(
        &FullName::with_schema("public", "table1"),
        &AliasOpt::none(),
    );
    let commands = builder.as_node_list(&[NodeInner::AlterTableCmd(command).into()]);
    let statement = builder.alter_table_stmt(relation.into(), commands, ObjectType::ObjectTable);
    AlterRelation::try_from_with_tokens(&statement, &IVec::default())
}
