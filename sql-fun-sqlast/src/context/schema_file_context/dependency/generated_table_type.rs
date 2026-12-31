use crate::{
    context::{
        SchemaFileContext, TypeId,
        dependency::{CatalogDependent, DependencyRemovalSource},
    },
    sem::{AnalysisError, TableId},
};

#[derive(Debug)]
pub struct GeneratedTableType(TableId, TypeId);

impl GeneratedTableType {
    pub const fn new(table_id: TableId, type_id: TypeId) -> Self {
        Self(table_id, type_id)
    }
}

impl CatalogDependent for GeneratedTableType {
    fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool {
        source.removes_table(self.0)
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            context.inner.catalog.remove_named_type(self.1, source);
            return Ok(());
        }
        todo!(
            "remove generated type through its owning table when the owner must also be removed (#1506)"
        )
    }
}
