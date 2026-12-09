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
    ) -> Result<(), AnalysisError> {
        let Some(target) = alteration.resolved_target() else {
            return AnalysisError::raise_unexpected_none("applicable column rename target");
        };
        let Some(mut table) = self.get_table_impl(target.full_name()).cloned() else {
            return AnalysisError::raise_unexpected_none("bound column rename table");
        };
        table.stage_alter(alteration)?;
        table.rename_column_dependencies(rename, true)?;
        let updates = RenameUpdates::prepare_column(self, rename)?;
        if let Some(column) = rename.source()
            && let Some(source) = column.name()
        {
            let name = target.full_name();
            self.inner.catalog.move_type_dependency_endpoint(
                &DependencyIdentity::Column(name.clone(), source.clone()),
                &DependencyIdentity::Column(
                    name.clone(),
                    rename.destination().clone(),
                ),
            );
        }
        self.inner.catalog.store_table(target.full_name(), &table);
        updates.commit(&mut self.inner.catalog, target);
        if let Some(source) = rename.source()
            && let Some(column) = source.name()
        {
            let mut destination = column.clone();
            rename.rename_name(&mut destination);
            self.inner.catalog.move_column_default(
                target.full_name(),
                &table,
                column,
                &destination,
            );
        }
        for mut sequence in self.sequences_owned_by(target) {
            if let Some(mut column) = sequence.owning_column().cloned() {
                rename.rename_name(&mut column);
                if sequence.owning_column() != Some(&column) {
                    sequence.bind_owner(target, &column);
                    self.inner
                        .catalog
                        .store_sequence(sequence.name(), &sequence);
                }
            }
        }
        Ok(())
    }
}
