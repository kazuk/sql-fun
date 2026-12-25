#[cfg(feature = "sqlite")]
use crate::context::ParseContext;
#[cfg(feature = "sqlite")]
use crate::context::SchemaFileContext;
#[cfg(feature = "sqlite")]
use crate::names::ColumnName;
#[cfg(feature = "sqlite")]
use crate::names::FullName;
#[cfg(feature = "sqlite")]
use crate::names::TableName;
#[cfg(feature = "sqlite")]
use crate::sem::AnalysisError;
#[cfg(feature = "sqlite")]
use crate::sem::CreateIndex;
#[cfg(feature = "sqlite")]
use crate::sem::IndexElementCollection;
#[cfg(feature = "sqlite")]
use crate::test_helpers::column_rename;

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
