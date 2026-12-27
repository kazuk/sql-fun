use crate::{
    ast::CreateTableMode,
    catalog_objects::Table,
    context::ParseContext,
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, ColumnDefinition, Constraint, CreateTable,
        PgBuiltInType, PrimaryKeyConstraint,
    },
    test_helpers::source_span,
};

pub(crate) fn table_with_primary_key(context: &impl ParseContext) -> Result<Table, AnalysisError> {
    let name = TableName::from(FullName::with_schema("public", "items"));
    let id = ColumnName::from("id");
    let source = source_span();
    let definition = CreateTable::new(
        &name,
        vec![ColumnDefinition::new(
            &Some(id.clone()),
            Some(&PgBuiltInType::int4()),
            Some(true),
            &[],
        )],
        CreateTableMode::from_if_not_exists(false),
        false,
        &source,
    );
    let primary_key = PrimaryKeyConstraint::new("items_pk", &[id]);
    let constraint = Constraint::primary_key(&primary_key);
    let alteration = AlterTable::new(
        &name,
        &[AlterObjSubCommand::add_constraint(&constraint)],
        &source,
    );
    let mut table = Table::from_create_table(&definition, context);
    table.stage_alter(&alteration)?;
    Ok(table)
}
