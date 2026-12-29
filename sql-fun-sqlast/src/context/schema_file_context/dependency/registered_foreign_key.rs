use std::sync::Arc;

use crate::{
    context::{
        SchemaFileContext, TableInfoRead,
        dependency::{CatalogDependent, DependencyRemovalSource},
        schema_file_context::dependency::ForeignKeyIdentity,
    },
    names::ConstraintName,
    sem::{AnalysisError, TableId},
};

#[derive(Debug)]
pub struct RegisteredForeignKey {
    table: TableId,
    identity: ForeignKeyIdentity,
}

impl RegisteredForeignKey {
    pub fn new(table_id: &TableId, identity: &ForeignKeyIdentity) -> Self {
        Self {
            table: *table_id,
            identity: identity.clone(),
        }
    }
}

impl CatalogDependent for RegisteredForeignKey {
    fn renamed_constraint(&self, name: &ConstraintName) -> Option<Arc<dyn CatalogDependent>> {
        let identity = match self.identity {
            ForeignKeyIdentity::Table(_) => ForeignKeyIdentity::Table(name.clone()),
            ForeignKeyIdentity::Inline(_) => ForeignKeyIdentity::Inline(name.clone()),
            ForeignKeyIdentity::InlineSlot(_) => return None,
        };
        Some(Arc::new(Self {
            table: self.table,
            identity,
        }))
    }
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.table) {
            return Ok(());
        }
        let Some((name, mut table)) = context
            .get_table_by_id(self.table)
            .map(|(name, table)| (name.clone(), table.clone()))
        else {
            return AnalysisError::raise_unexpected_none("dependent foreign key table");
        };
        let removed = match &self.identity {
            ForeignKeyIdentity::Inline(name) => {
                table.remove_catalog_inline_foreign_key(Some(name), None)
            }
            ForeignKeyIdentity::InlineSlot(slot) => {
                table.remove_catalog_inline_foreign_key(None, Some(*slot))
            }
            ForeignKeyIdentity::Table(name) => table.remove_catalog_foreign_key(name),
        };
        if !removed {
            return AnalysisError::raise_unexpected_none("dependent foreign key");
        }
        source.record_table_history(&mut table);
        context.inner.catalog.store_table(&name, &table);
        Ok(())
    }
}
