//! Prepare every dependent edit before publishing any catalog changes.

use crate::{
    context::{
        SchemaFileContext, SequenceInfoRead, TableInfoRead, dependency::DependencyIdentity,
        schema_file_context::table_rename::RenameUpdates,
    },
    sem::{AlterTable, AnalysisError, ColumnRename},
};
impl SchemaFileContext {
    pub(super) fn apply_column_rename(
        &mut self,
        alteration: &AlterTable,
        rename: &ColumnRename,
        history: Option<&AlterTable>,
    ) -> Result<(), AnalysisError> {
        let Some(target) = alteration.resolved_target(self) else {
            return AnalysisError::raise_unexpected_none("applicable column rename target");
        };
        let Some(mut table) = self.get_table_impl(target.full_name()).cloned() else {
            return AnalysisError::raise_unexpected_none("bound column rename table");
        };
        // Capture owners before the dependency target and the stored column name diverge.
        let sequences = self.sequences_owned_by(&target);
        let previous = table.clone();
        table.stage_alter_pass(alteration, history)?;
        table.rename_column_dependencies(rename, true)?;
        let updates = RenameUpdates::prepare_column(self, rename)?;
        self.inner
            .catalog
            .sync_table_expression_dependencies(&mut table, &previous)?;
        self.inner.catalog.store_table(target.full_name(), &table);
        updates.commit(&mut self.inner.catalog);
        if let Some(source) = rename.source()
            && let Some(column) = source.name()
        {
            let mut destination = column.clone();
            rename.rename_name(&mut destination);
            let original = DependencyIdentity::TableColumn(table.id(), column.clone());
            let renamed = DependencyIdentity::TableColumn(table.id(), destination.clone());
            self.inner
                .catalog
                .move_outgoing_type_dependencies(&original, &renamed);
            self.inner
                .catalog
                .rekey_dependency_target(&original, &renamed);
        }
        for mut sequence in sequences {
            if let Some(mut column) = sequence.owning_column().cloned() {
                rename.rename_name(&mut column);
                if sequence.owning_column() != Some(&column) {
                    sequence.rename_owning_column(&column);
                    self.store_owned_sequence_update(&sequence);
                }
            }
        }
        Ok(())
    }
}
