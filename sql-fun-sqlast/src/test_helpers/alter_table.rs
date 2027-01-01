use crate::context::IndexInfoWrite;
#[cfg(feature = "sqlite")]
use crate::{
    context::SchemaFileContext, names::ColumnName, names::FullName, names::TableName,
    sem::AnalysisError, sem::CreateIndex, sem::IndexElementCollection, test_helpers::column_rename,
};

#[cfg(feature = "sqlite")]
pub(crate) fn sqlite_drop_index_context() -> Result<SchemaFileContext, AnalysisError> {
    let context = column_rename::sqlite_schema(&["CREATE TABLE t(a,b)"])?;
    // SQLite CREATE INDEX semantic conversion is separately tracked by #552.
    // Supply explicit catalog metadata to exercise DROP's index contract.
    let columns = IndexElementCollection::from_column_names(&vec![ColumnName::from("a")].into());
    let index = CreateIndex::new(
        &FullName::with_schema("main", "ix"),
        &TableName::from(FullName::with_schema("main", "t")),
        &columns,
    );
    context.apply_create_index(&index)
}
