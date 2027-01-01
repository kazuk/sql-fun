// Schema-chain coverage for the analyzer, dependency graph and catalog layers.
#[cfg(test)]
mod drop_table_tests;

use crate::context::FrozenPendingSqliteForeignKeys;

use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::{ForeignTable, Index, RelationDependencies, Sequence, Table, Trigger},
    context::{
        AlterTableApplication, AlterTableApplicationError, ExtensionInfoRead, ForeignTableInfoRead,
        FrozenBaseContext, FrozenCatalogAccess, GetSourcePathWithSpan, IndexInfoRead, ParseContext,
        SequenceInfoRead, TableInfoRead, TableInfoWrite, TriggerInfoRead,
        dependency::{
            CatalogDependent, DependencyDropAnalysis, DependencyIdentity, DependencyInfoRead,
            DependencyKind, DependencyRegistration, DependencyRemovalSource,
        },
        schema_file_context::{
            SchemaCatalog, SchemaFileContext,
            dependency::{OwnedIndex, PendingSqliteForeignKeys},
            layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError},
            pending_sqlite_foreign_keys::PendingSqliteForeignKeyIndex,
        },
        table_info,
    },
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        ActivationOutcome, AlterForeignTable, AlterObjSubCommand, AlterTable, AnalysisError,
        AnalysisProblem, ColumnDropOutcome, ConstraintAction, ConstraintChangeOutcome, CreateIndex,
        DescendantChange, DropTable, ExtensionMembershipChange, ForeignTableId, IndexRename,
        InheritedDeclarations, Kind, OwnershipIdentity, PartitionChange, PartitionChild,
        PartitionIndexAction, PartitionIndexPlan, SemAst, SourcePathWithSpan, TableAlterRequest,
        TableId, TriggerGranularity, expand_relation_search_path, problem::CreationProblem,
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;

enum PartitionTarget<'a> {
    Table(&'a mut Table),
    Foreign(&'a mut ForeignTable),
}
impl<'a> PartitionTarget<'a> {
    const fn table(child: &'a mut Table) -> Self {
        Self::Table(child)
    }
    const fn foreign(child: &'a mut ForeignTable) -> Self {
        Self::Foreign(child)
    }

    const fn id(&self) -> PartitionChild {
        match self {
            Self::Table(t) => PartitionChild::table(t.id()),
            Self::Foreign(t) => PartitionChild::foreign_table(t.id()),
        }
    }
}
#[derive(Debug)]
pub(super) struct DependentTable(TableId);

impl DependentTable {
    pub(super) fn extension_registration(id: TableId) -> DependencyRegistration {
        Self::registration(id, DependencyKind::ExtensionMember)
    }

    pub(super) fn registration(id: TableId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Table(id),
            kind,
            std::sync::Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for DependentTable {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_table_for_drop(self.0, source)
    }
}

#[derive(Debug)]
pub(super) struct DependentColumn(TableId, ColumnName);

impl DependentColumn {
    pub(super) const fn new(table: TableId, column: ColumnName) -> Self {
        Self(table, column)
    }
}

impl CatalogDependent for DependentColumn {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            return Ok(());
        }
        context.remove_table_column(self.0, &self.1, source)
    }
}

impl SchemaFileContext {
    pub(super) fn remove_table_column(
        &mut self,
        id: TableId,
        column: &ColumnName,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, previous)) = self.get_table_by_id(id) else {
            return AnalysisError::raise_unexpected_input("dependent column table is missing");
        };
        let (name, previous) = (name.clone(), previous.clone());
        let mut table = previous.clone();
        table.stage_column_removal(column);
        source.record_table_history(&mut table);
        let catalog = &mut self.inner.catalog;
        catalog.sync_table_expression_dependencies(&mut table, &previous)?;
        catalog.clear_dependencies(&DependencyIdentity::ColumnDefault(id, column.clone()));
        catalog.clear_dependencies(&DependencyIdentity::GeneratedColumn(id, column.clone()));
        catalog.clear_dependencies(&DependencyIdentity::TableColumn(id, column.clone()));
        catalog.store_table(&name, &table);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct UnnamedCheck(TableId, ColumnName, usize);

impl UnnamedCheck {
    pub(super) const fn new(table: TableId, column: ColumnName, ordinal: usize) -> Self {
        Self(table, column, ordinal)
    }
}

impl CatalogDependent for UnnamedCheck {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            return Ok(());
        }
        let Some((name, previous)) = context.get_table_by_id(self.0) else {
            return AnalysisError::raise_unexpected_input("dependent CHECK table is missing");
        };
        let (name, previous) = (name.clone(), previous.clone());
        let mut table = previous.clone();
        table.remove_unnamed_check(&self.1, self.2);
        source.record_table_history(&mut table);
        let catalog = &mut context.inner.catalog;
        catalog.sync_table_expression_dependencies(&mut table, &previous)?;
        catalog.store_table(&name, &table);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct NamedCheck(TableId, ConstraintName);

impl NamedCheck {
    pub(super) const fn new(table: TableId, name: ConstraintName) -> Self {
        Self(table, name)
    }
}

impl CatalogDependent for NamedCheck {
    fn renamed_constraint(&self, name: &ConstraintName) -> Option<Arc<dyn CatalogDependent>> {
        Some(Arc::new(Self(self.0, name.clone())))
    }
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            return Ok(());
        }
        let Some((name, table)) = context.get_table_by_id(self.0) else {
            return AnalysisError::raise_unexpected_input("dependent CHECK table is missing");
        };
        let name = name.clone();
        let mut table = table.clone();
        table.remove_named_check(&self.1);
        source.record_table_history(&mut table);
        context.inner.catalog.store_table(&name, &table);
        Ok(())
    }
}

impl Definition<FullName> for Table {
    type Deletion = SourcePathWithSpan;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.get_table_impl(key)
    }
}

impl IdentifiedDefinition<FullName> for Table {
    type Id = TableId;
    fn identity(&self) -> TableId {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: TableId) -> Option<&FullName> {
        Some(base.get_table_by_id(id)?.0)
    }
}

#[derive(Clone, Debug)]
pub struct TableDefinitionCollection {
    children: std::collections::HashMap<DependencyIdentity, Vec<DependencyIdentity>>,
    partitions: std::collections::HashMap<DependencyIdentity, Vec<DependencyIdentity>>,
    definitions: LayeredCatalogMap<FullName, Table>,
    constraints: ConstraintIndex,
    pending_sqlite_foreign_keys: PendingSqliteForeignKeyIndex,
}

impl TableDefinitionCollection {
    pub(super) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            children: Default::default(),
            partitions: Default::default(),
            definitions: LayeredCatalogMap::new(base),
            constraints: ConstraintIndex::new(base),
            pending_sqlite_foreign_keys: PendingSqliteForeignKeyIndex::new(base),
        }
    }

    pub(super) fn sqlite_name(&self, name: &FullName) -> Option<FullName> {
        let table = self.definitions.get(name)?;
        Some(self.definitions.by_id(table.id())?.0.clone())
    }

    pub(super) fn insert_create_table(&mut self, name: &FullName, mut definition: Table) {
        definition.publish_generated_sequences();
        if let Some(old) = self.definitions.get(name) {
            self.constraints.update(name, old, false);
            self.pending_sqlite_foreign_keys.update(old, false);
        }
        self.constraints.update(name, &definition, true);
        self.pending_sqlite_foreign_keys.update(&definition, true);
        self.definitions.insert(name, definition);
    }

    fn remove(&mut self, key: &FullName, id: TableId, source: SourcePathWithSpan) {
        let Some(table) = self.definitions.get(key).filter(|table| table.id() == id) else {
            return;
        };
        self.constraints.update(key, table, false);
        self.pending_sqlite_foreign_keys.update(table, false);
        self.definitions.remove(key, source);
    }

    pub(in crate::context) fn pending_sqlite_foreign_keys(
        &self,
        name: &FullName,
    ) -> Option<&PendingSqliteForeignKeys> {
        self.pending_sqlite_foreign_keys.get(name)
    }

    pub(super) fn rekey(&mut self, old: &FullName, new: &FullName) -> Result<(), RekeyError> {
        self.definitions.rekey(old, new)?;
        let table = self.definitions.get(new).expect("moved table");
        self.constraints.update(old, table, false);
        self.constraints.update(new, table, true);
        Ok(())
    }
}

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Copy only the affected name's owner set on first write in a layer.
/// An empty set masks every inherited owner of that name.
#[derive(Clone, Debug)]
struct ConstraintIndex {
    base: FrozenBaseContext,
    bindings: HashMap<FullName, HashSet<TableId>>,
}

impl ConstraintIndex {
    fn new(base: &FrozenBaseContext) -> Self {
        Self {
            base: base.clone(),
            bindings: HashMap::new(),
        }
    }

    fn get(&self, key: &FullName) -> Option<&HashSet<TableId>> {
        match self.bindings.get(key) {
            Some(ids) => Some(ids),
            None => self.base.constraint_bindings(key),
        }
    }

    fn update(&mut self, key: &FullName, table: &Table, add: bool) {
        for name in table.stored_constraint_names() {
            let qualified = key.replace_local_name(name);
            let ids = self.bindings.entry(qualified).or_insert_with_key(|key| {
                self.base
                    .constraint_bindings(key)
                    .cloned()
                    .unwrap_or_default()
            });
            if add {
                ids.insert(table.id());
            } else {
                ids.remove(&table.id());
            }
        }
    }
}

impl SchemaCatalog {
    pub(super) fn rekey_table(&mut self, old: &FullName, new: &FullName) -> Result<(), RekeyError> {
        self.tables.rekey(old, new)
    }

    pub(super) fn sync_inheritance(
        &mut self,
        child: &DependencyIdentity,
        old: &[DependencyIdentity],
        new: &[DependencyIdentity],
    ) {
        for parent in old.iter().chain(new) {
            let attach = new.contains(parent);
            if attach == old.contains(parent) {
                continue;
            }
            let children = self
                .tables
                .children
                .entry(parent.clone())
                .or_insert_with(|| self.base.inheritance_children(parent).to_vec());
            if attach {
                children.push(child.clone());
            } else {
                children.retain(|id| id != child);
            }
        }
    }
    pub(super) fn sync_partitions(
        &mut self,
        child: &DependencyIdentity,
        old: &[DependencyIdentity],
        new: &[DependencyIdentity],
    ) {
        for parent in old.iter().chain(new) {
            let attach = new.contains(parent);
            if attach == old.contains(parent) {
                continue;
            }
            let children = self
                .tables
                .partitions
                .entry(parent.clone())
                .or_insert_with(|| self.base.partition_children(parent).to_vec());
            if attach {
                children.push(child.clone());
            } else {
                children.retain(|id| id != child);
            }
        }
    }
}

impl TableInfoRead for SchemaCatalog {
    fn table_dependency_targets(&self, id: TableId) -> Option<Vec<DependencyIdentity>> {
        table_info::table_dependency_targets(self, id)
    }

    fn frozen_pending_sqlite_foreign_keys(
        &self,
        _access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<FrozenPendingSqliteForeignKeys<'_>> {
        self.tables
            .pending_sqlite_foreign_keys(name)
            .map(FrozenPendingSqliteForeignKeys::new)
    }

    fn constraint_bindings(&self, key: &FullName) -> Option<&HashSet<TableId>> {
        self.tables.constraints.get(key)
    }
    fn inheritance_children(&self, parent: &DependencyIdentity) -> &[DependencyIdentity] {
        self.tables
            .children
            .get(parent)
            .map_or_else(|| self.base.inheritance_children(parent), Vec::as_slice)
    }

    /// Direct partitions in the effective catalog.
    fn partition_children(&self, parent: &DependencyIdentity) -> &[DependencyIdentity] {
        self.tables
            .partitions
            .get(parent)
            .map_or_else(|| self.base.partition_children(parent), Vec::as_slice)
    }

    fn get_table_by_id(&self, id: TableId) -> Option<(&FullName, &Table)> {
        self.tables.definitions.by_id(id)
    }

    fn get_table_impl(&self, key: &FullName) -> Option<&Table> {
        self.tables.definitions.get(&self.relation_identity(key))
    }
}

impl SchemaFileContext {
    fn remove_sqlite_table_indexes(
        &mut self,
        table: TableId,
        source: &SourcePathWithSpan,
    ) -> Result<(), AnalysisError> {
        let removals: Vec<_> = self
            .indexes_for_table_id(table)
            .into_iter()
            .map(|index| OwnedIndex::drop_registration(index.id()))
            .collect();
        self.apply_dependency_removals(
            &removals,
            DependencyRemovalSource::from_sqlite_table_drop(source),
        )
    }

    fn apply_postgres_table_drop(&mut self, statement: &DropTable) -> Result<(), AnalysisError> {
        let Some(plan) = statement.postgres_plan() else {
            return Ok(());
        };
        let Some(application) = plan.application() else {
            return Ok(());
        };
        let source = DependencyRemovalSource::from_table_drop(statement);
        self.apply_dependency_removals(application.dependents(), source)?;
        for &(id, _) in application.tables() {
            self.remove_table_for_drop(id, source)?;
        }
        Ok(())
    }

    pub(super) fn remove_table_for_drop(
        &mut self,
        id: TableId,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, table)) = self.get_table_by_id(id) else {
            return Ok(());
        };
        let (name, table) = (name.clone(), table.clone());
        let Some(deletion) = source.source_span() else {
            return AnalysisError::raise_unexpected_none("table deletion source");
        };
        let member = OwnershipIdentity::named(ObjectKind::TABLE, &name);
        if let Some(extension) = self.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            self.inner.catalog.apply_extension_membership(&change);
        }
        if table.is_partition() {
            self.inner.catalog.sync_partitions(
                &DependencyIdentity::Table(id),
                table.parents(),
                &[],
            );
        } else {
            self.inner.catalog.sync_inheritance(
                &DependencyIdentity::Table(id),
                table.parents(),
                &[],
            );
        }
        self.inner.catalog.clear_dropped_table_dependencies(&table);
        self.inner
            .catalog
            .tables
            .remove(&name, id, deletion.clone());
        self.inner.catalog.renamed_relations.insert(name);
        Ok(())
    }

    fn table_for_update(&self, name: &TableName) -> Option<(FullName, Table)> {
        expand_relation_search_path(self, name.full_name(), |key| {
            let table = self.get_table_impl(key)?.clone();
            // A declaration may be unqualified even when its catalog key is
            // qualified. Retain the key that actually matched the lookup.
            Some((key.clone(), table))
        })
    }
}

impl SchemaFileContext {
    fn alter_indexes(
        &mut self,
        statement: &AlterTable,
        table: &FullName,
    ) -> Result<Vec<CreateIndex>, AlterTableApplicationError> {
        let candidates: Vec<_> = if let Some(indexes) = statement.addition_indexes() {
            indexes.to_vec()
        } else {
            statement
                .implicit_indexes()
                .iter()
                .cloned()
                .map(|index| index.with_table_identity(table))
                .collect()
        };
        let mut indexes = Vec::new();
        for mut index in candidates {
            if !index.bind_pending_table(self) {
                return AnalysisError::raise_unexpected_none("index target table")
                    .map_err(Into::into);
            }
            if !self.permits_relation_creation(index.name(), Kind::index(), false, false)? {
                return Err(AlterTableApplicationError::Rejected);
            }
            if CreateIndex::contains_name(&indexes, index.name()) {
                self.report_analysis_problem(AnalysisProblem::creation(
                    CreationProblem::relation(
                        index.name(),
                        Kind::index(),
                        Kind::index(),
                        &self.creation_span(),
                    ),
                ))?;
                return Err(AlterTableApplicationError::Rejected);
            }
            indexes.push(index);
        }
        Ok(indexes)
    }

    fn apply_index_adoptions(
        &mut self,
        statement: &AlterTable,
    ) -> Result<bool, AlterTableApplicationError> {
        let mut applied = false;
        for adoption in statement.adoptions().entries() {
            let destination = adoption.destination();
            let original_index = self
                .get_index_by_id(adoption.id())
                .ok_or_else(|| AnalysisError::unexpected_input_error("adopted index"))?;
            let original = original_index.name().clone();
            let index = original_index
                .clone()
                .for_adoption(destination, adoption.deferrable());
            if &original == destination {
                self.store_updated_index(&index)?;
            } else {
                if !self.permits_relation_creation(destination, Kind::index(), false, false)? {
                    return Err(AlterTableApplicationError::Rejected);
                }
                self.apply_index_rename(&original, &index)?;
            }
            applied = true;
        }
        Ok(applied)
    }

    fn apply_registered_constraint_removals(
        &mut self,
        table: TableId,
        statement: &AlterTable,
    ) -> Result<(), AnalysisError> {
        for command in statement.commands() {
            if let AlterObjSubCommand::ChangeConstraint(change) = command
                && change.outcome() == ConstraintChangeOutcome::Valid
                && matches!(change.action(), ConstraintAction::Drop(_))
            {
                self.apply_dependency_removals(
                    change.dependency_removals(),
                    DependencyRemovalSource::from_alter_table(statement),
                )?;
                self.clear_dependencies(&DependencyIdentity::Constraint(
                    table,
                    change.name().clone(),
                ));
            }
        }
        Ok(())
    }

    fn apply_registered_constraint_changes(
        &mut self,
        alter_table: &AlterTable,
        table: TableId,
    ) -> Result<(), AnalysisError> {
        for command in alter_table.commands() {
            let AlterObjSubCommand::ChangeConstraint(change) = command else {
                continue;
            };
            if change.outcome() == ConstraintChangeOutcome::Valid
                && !matches!(change.action(), ConstraintAction::Drop(_))
            {
                let identity = DependencyIdentity::Constraint(table, change.name().clone());
                for edge in self.registered_dependents(&identity).to_vec() {
                    edge.change_constraint(self, alter_table, change)?;
                }
            }
        }
        Ok(())
    }
}

impl SchemaFileContext {
    fn apply_activation_effects(&mut self, statement: &AlterTable) -> Result<(), AnalysisError> {
        for command in statement.commands() {
            let AlterObjSubCommand::Activation(change) = command else {
                continue;
            };
            let ActivationOutcome::Resolved(identities) = change.outcome() else {
                continue;
            };
            for identity in identities {
                self.update_activation(identity, change.mode())?;
            }
        }
        Ok(())
    }

    fn apply_column_dependents(
        &mut self,
        id: TableId,
        alter_table: &AlterTable,
    ) -> Result<(), AnalysisError> {
        for change in alter_table
            .commands()
            .iter()
            .filter_map(AlterObjSubCommand::column_drop)
        {
            if change.outcome() != ColumnDropOutcome::Applicable {
                continue;
            }
            if self.dialect() != Dialect::postgres() {
                todo!("SQLite DROP COLUMN catalog application (#1076)");
            }
            let column = change.bound_column().clone();
            self.apply_dependency_removals(
                change.removals(),
                DependencyRemovalSource::from_alter_table(alter_table),
            )?;
            self.clear_dependencies(&DependencyIdentity::TableColumn(id, column.clone()));
            self.clear_dependencies(&DependencyIdentity::ColumnDefault(id, column.clone()));
            self.clear_dependencies(&DependencyIdentity::GeneratedColumn(id, column));
        }

        Ok(())
    }

    fn apply_partition_changes(
        &mut self,
        table: &Table,
        alter_table: &AlterTable,
    ) -> Result<(), AnalysisError> {
        for command in alter_table.commands() {
            if let AlterObjSubCommand::Partition(change) = command
                && !change.finalize()
            {
                let id = match change.child().expect("validated partition") {
                    PartitionChild::Table(id) => id,
                    PartitionChild::ForeignTable(id) => {
                        let binding = self
                            .foreign_table_binding(id)
                            .expect("visible foreign partition");
                        self.apply_foreign_partition(
                            table,
                            binding.name().clone(),
                            binding.definition().clone(),
                            change,
                            alter_table.get_source_path_with_span(),
                        )?;
                        continue;
                    }
                };
                let (name, original) = self.get_table_by_id(id).expect("visible partition");
                let name = name.clone();
                let original = original.clone();
                let mut child = original.clone();
                if change.attach() {
                    child.attach_foreign_keys(table)?;
                    self.register_new_foreign_keys(&child, Some(&original));
                } else {
                    child.materialize_partition_constraints(self)?;
                    if change.concurrent() {
                        child.retain_detach_check(table, self)?;
                    }
                }
                self.partition_objects(
                    table,
                    &mut child,
                    change.attach(),
                    change.indexes(),
                    Some(alter_table.get_source_path_with_span()),
                )?;
                child.apply_partition(change);
                self.sync_associations(&child, Some(&original));
                self.inner
                    .catalog
                    .sync_table_expression_dependencies(&mut child, &original)?;
                self.inner.catalog.store_table(&name, &child);
            }
        }
        Ok(())
    }
    fn apply_foreign_partition(
        &mut self,
        parent: &Table,
        key: FullName,
        mut child: ForeignTable,
        change: &PartitionChange,
        location: &SourcePathWithSpan,
    ) -> Result<(), AnalysisError> {
        self.partition_triggers(
            parent,
            &mut PartitionTarget::foreign(&mut child),
            change.attach(),
            Some(location),
        )?;
        let id = DependencyIdentity::ForeignTable(child.id());
        let target = DependencyIdentity::Table(parent.id());
        let previous = child.partition_parent().cloned();
        let old_targets = self
            .inner
            .catalog
            .semantic_dependency_targets(|v| child.visit_references(v))?
            .into_vec();
        child.apply_partition(change, parent, self)?;
        self.sync_foreign_partition_dependencies(&child, &old_targets)?;
        self.inner.catalog.sync_partitions(
            &id,
            previous.as_slice(),
            child.partition_parent().cloned().as_slice(),
        );
        if change.attach() {
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    id,
                    DependencyKind::Owned,
                    std::sync::Arc::new(child.id()),
                ),
            );
        } else {
            self.unregister_dependency(&target, &id);
        }
        self.inner.catalog.foreign_tables.insert(&key, child);
        Ok(())
    }
    fn sync_foreign_partition_dependencies(
        &mut self,
        child: &ForeignTable,
        previous: &[DependencyIdentity],
    ) -> Result<(), AnalysisError> {
        let current = self
            .inner
            .catalog
            .semantic_dependency_targets(|v| child.visit_references(v))?
            .into_vec();
        let id = DependencyIdentity::foreign_table(child.id());
        for target in previous {
            if !current.contains(target) {
                self.unregister_dependency(target, &id);
            }
        }
        for target in current {
            if !previous.contains(&target)
                && target != id
                && !matches!(&target,DependencyIdentity::ForeignColumn(owner,_) if *owner==child.id())
            {
                self.register_dependency(
                    target,
                    DependencyRegistration::new(
                        id.clone(),
                        DependencyKind::Normal,
                        std::sync::Arc::new(child.id()),
                    ),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod foreign_partition_tests {
    use crate::{
        context::{
            ForeignTableInfoRead, ParseContext, SearchPathWrite, TableInfoRead, TriggerInfoRead,
            TypeInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::{ColumnName, SchemaName},
        sem::{ActivationMode, PgBuiltInType, TablePartitionBound, TriggerIdentity},
        test_helpers,
        test_helpers::{
            TestParseContext, apply_ownership_sql, foreign_schema, schema_creation_child as child,
            schema_postgres,
        },
    };
    #[rstest::rstest]
    #[case("15", true)]
    #[case("16", true)]
    #[case("17", true)]
    #[case("18", true)]
    #[case("19", false)]
    fn concurrent_detach_check(
        #[case] version: &str,
        #[case] retains: bool,
    ) -> testresult::TestResult {
        let mut inventory = TestParseContext::default().with_postgres_version(version);
        inventory.set_search_path(&[SchemaName::from("public")]);
        inventory.setup_type(PgBuiltInType::int4());
        inventory.setup_type(PgBuiltInType::bool());
        for operator in ["=", ">=", "<"] {
            inventory.setup_binary(operator, "int4", "int4", "bool", true);
        }
        let layer = schema_postgres(
            "
            CREATE FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
            CREATE TABLE p(i integer) PARTITION BY LIST(i);
            CREATE FOREIGN TABLE f(i integer) SERVER srv;
            ALTER TABLE p ATTACH PARTITION f FOR VALUES IN (1);
            ALTER TABLE p DETACH PARTITION f CONCURRENTLY;
            CREATE TABLE r(i integer) PARTITION BY RANGE(i);
            CREATE FOREIGN TABLE g(i integer) SERVER srv;
            ALTER TABLE r ATTACH PARTITION g FOR VALUES FROM (1) TO (4);
            ALTER TABLE r DETACH PARTITION g CONCURRENTLY;",
            child(inventory.freeze()),
        )?;
        for leaf in ["f", "g"] {
            let table = layer.foreign_table(&test_helpers::name(leaf)).unwrap();
            assert!(table.partition_parent().is_none());
            assert_eq!(table.checks().len(), usize::from(retains));
            if retains {
                assert_eq!(table.checks()[0].name(), format!("{leaf}_i_check"));
                assert!(table.checks()[0].validated());
            }
        }
        Ok(())
    }

    #[test]
    fn collision_preserves_local_trigger_and_all_edges() -> testresult::TestResult {
        let base = test_helpers::schema(&[
            "CREATE FOREIGN DATA WRAPPER wrapper",
            "CREATE SERVER srv FOREIGN DATA WRAPPER wrapper",
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE FOREIGN TABLE f(i integer) SERVER srv",
            "CREATE FUNCTION audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
            "CREATE TRIGGER earlier BEFORE INSERT ON p FOR EACH ROW EXECUTE FUNCTION audit()",
            "CREATE TRIGGER later BEFORE INSERT ON p FOR EACH ROW EXECUTE FUNCTION audit()",
            "CREATE TRIGGER later BEFORE INSERT ON f FOR EACH ROW EXECUTE FUNCTION audit()",
            "ALTER FOREIGN TABLE f DISABLE TRIGGER later",
        ])?
        .freeze();
        let f = test_helpers::name("f");
        let parent =
            DependencyIdentity::table(base.get_table_impl(&test_helpers::name("p")).unwrap().id());
        let table = base.foreign_table(&f).unwrap();
        let id = DependencyIdentity::foreign_table(table.id());
        let local = TriggerIdentity::postgres(&f, &test_helpers::name("later"));
        let earlier = TriggerIdentity::postgres(&f, &test_helpers::name("earlier"));
        let rejected = apply_ownership_sql(
            child(base.clone()),
            "ALTER TABLE p ATTACH PARTITION f DEFAULT",
        )?
        .into_context();
        assert!(!rejected.problems().is_empty());
        let retained = rejected.foreign_table(&f).unwrap();
        assert!(retained.partition_parent().is_none());
        assert!(retained.partition_bound().is_none());
        assert!(rejected.partition_children(&parent).is_empty());
        assert_eq!(
            test_helpers::trigger_names(&rejected, &f),
            test_helpers::trigger_names(&test_helpers::ownership_test_layer(&base), &f)
        );
        assert!(rejected.trigger(&earlier).is_none());
        assert_eq!(
            rejected.dependency_targets(&id),
            base.dependency_targets(&id)
        );
        assert_eq!(rejected.direct_dependents(&id), base.direct_dependents(&id));
        assert_eq!(
            rejected.direct_dependents(&parent),
            base.direct_dependents(&parent)
        );
        let trigger = rejected.trigger(&local).unwrap();
        assert_eq!(trigger.identity(), base.trigger(&local).unwrap().identity());
        assert_eq!(trigger.activation(), ActivationMode::Disabled);
        assert!(trigger.partition_parent().is_none());
        Ok(())
    }
    #[test]
    fn foreign_partition_changes_survive_layers() -> testresult::TestResult {
        let base = foreign_schema(
            "
            CREATE TABLE p(i integer) PARTITION BY LIST(i);
            CREATE FOREIGN TABLE f(i integer OPTIONS (source 'remote_i')) SERVER srv OPTIONS (source 'remote');
        ",
        )?
        .freeze();
        let f = test_helpers::name("f");
        let parent =
            DependencyIdentity::Table(base.get_table_impl(&test_helpers::name("p")).unwrap().id());
        let original = base.foreign_table(&f).unwrap();
        let row_type = base.type_id_impl(&f).unwrap();
        let id = DependencyIdentity::ForeignTable(original.id());
        let dependencies = base.dependency_targets(&id);
        assert!(dependencies.contains(&DependencyIdentity::foreign_server(
            original.server().unwrap()
        )));
        let attach = "ALTER TABLE p ATTACH PARTITION f FOR VALUES IN (1)";
        let attached = schema_postgres(attach, child(base.clone()))?.freeze();
        let rejected = apply_ownership_sql(child(attached.clone()), attach)?.into_context();
        assert!(!rejected.problems().is_empty());
        let detached = schema_postgres(
            "ALTER TABLE p DETACH PARTITION f; ALTER TABLE p DETACH PARTITION f FINALIZE;",
            child(attached.clone()),
        )?
        .freeze();
        let again = schema_postgres(attach, child(detached.clone()))?.freeze();
        let rejected = rejected.freeze();
        for (layer, linked) in [
            (&base, false),
            (&attached, true),
            (&rejected, true),
            (&detached, false),
            (&again, true),
        ] {
            let table = layer.foreign_table(&f).unwrap();
            assert_eq!(table.id(), original.id());
            assert_eq!(layer.type_id_impl(&f), Some(row_type));
            for dependency in dependencies {
                assert!(layer.dependency_targets(&id).contains(dependency));
            }
            assert_eq!(table.server().unwrap(), original.server().unwrap());
            assert_eq!(table.options().len(), 1);
            assert_eq!(table.column_options(&ColumnName::from("i")).len(), 1);
            assert_eq!(
                table.partition_parent(),
                if linked { Some(&parent) } else { None }
            );
            assert_eq!(
                matches!(table.partition_bound(),Some(TablePartitionBound::List(values)) if values.len()==1),
                linked
            );
            assert_eq!(layer.partition_children(&parent).contains(&id), linked);
            assert_eq!(layer.dependency_targets(&id).contains(&parent), linked);
            assert!(layer.inheritance_children(&parent).is_empty());
        }
        Ok(())
    }
}

impl SchemaFileContext {
    fn partition_objects(
        &mut self,
        parent: &Table,
        child: &mut Table,
        attach: bool,
        plan: &PartitionIndexPlan,
        location: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        if attach {
            self.apply_partition_indexes(child, plan)?;
        } else {
            self.detach_partition_indexes(parent, child);
        }
        self.partition_triggers(parent, &mut PartitionTarget::table(child), attach, location)
    }

    fn detach_partition_indexes(&mut self, parent: &Table, child: &mut Table) {
        let indexes = self
            .indexes_for_table_id(parent.id())
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        for index in indexes {
            if let Some(mut copy) = self
                .indexes_for_table_id(child.id())
                .into_iter()
                .find(|i| i.partition_parent() == Some(&index.id()))
                .cloned()
            {
                self.unregister_dependency(
                    &DependencyIdentity::Index(index.id()),
                    &DependencyIdentity::Index(copy.id()),
                );
                copy.detach_index();
                child.set_partition_key_index(&copy);
                self.inner.catalog.store_index(&copy);
            }
        }
    }
    fn partition_triggers(
        &mut self,
        parent: &Table,
        child: &mut PartitionTarget<'_>,
        attach: bool,
        location: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        let triggers = parent
            .owned_triggers(self)?
            .into_iter()
            .filter(|trigger| trigger.granularity() == TriggerGranularity::Row)
            .cloned()
            .collect::<Vec<_>>();
        for trigger in &triggers {
            self.change_partition_trigger(trigger, child, attach, location)?;
        }
        Ok(())
    }

    fn change_partition_trigger(
        &mut self,
        source: &Trigger,
        child: &mut PartitionTarget<'_>,
        attach: bool,
        location: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        let copy = source.clone_for_partition(child.id());
        if attach {
            self.register_trigger_definition(&copy)?;
        } else {
            if !self
                .trigger(copy.identity())
                .is_some_and(|t| t.partition_parent() == copy.partition_parent())
            {
                return Ok(());
            }
            self.inner.catalog.mask_trigger(copy.identity(), location);
        }
        let PartitionTarget::Table(child) = child else {
            return Ok(());
        };
        for id in self
            .partition_children(&DependencyIdentity::Table(child.id()))
            .to_vec()
        {
            if let DependencyIdentity::Table(id) = id
                && let Some((key, next)) = self.get_table_by_id(id)
            {
                let key = key.clone();
                let mut next = next.clone();
                self.change_partition_trigger(
                    &copy,
                    &mut PartitionTarget::table(&mut next),
                    attach,
                    location,
                )?;
                self.inner.catalog.store_table(&key, &next);
            } else if let DependencyIdentity::ForeignTable(id) = id
                && let Some(binding) = self.foreign_table_binding(id)
            {
                let key = binding.name().clone();
                let mut next = binding.definition().clone();
                self.change_partition_trigger(
                    &copy,
                    &mut PartitionTarget::foreign(&mut next),
                    attach,
                    location,
                )?;
                self.inner.catalog.foreign_tables.insert(&key, next);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod foreign_partition_trigger_tests {
    use crate::{
        context::{ForeignTableInfoRead, ParseContext, TriggerInfoRead},
        names::FullName,
        sem::{ActivationMode, TriggerIdentity},
        test_helpers,
        test_helpers::{schema_creation_child as child, schema_postgres},
    };

    #[test]
    fn renamed_foreign_leaf_uses_current_binding_through_subtree_changes() -> testresult::TestResult
    {
        let base = test_helpers::schema(&[
            "CREATE SCHEMA src",
            "CREATE FOREIGN DATA WRAPPER wrapper",
            "CREATE SERVER srv FOREIGN DATA WRAPPER wrapper",
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE TABLE branch(i integer) PARTITION BY LIST(i)",
            "CREATE FOREIGN TABLE src.f(i integer) SERVER srv",
            "CREATE FUNCTION audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
            "CREATE TRIGGER audit BEFORE INSERT ON p FOR EACH ROW EXECUTE FUNCTION audit()",
            "ALTER TABLE p ENABLE REPLICA TRIGGER audit",
            "CREATE TRIGGER local_row BEFORE INSERT ON src.f FOR EACH ROW EXECUTE FUNCTION audit()",
            "ALTER FOREIGN TABLE src.f ENABLE ALWAYS TRIGGER local_row",
            "ALTER SCHEMA src RENAME TO dst",
            "CREATE SCHEMA src",
            "CREATE FOREIGN TABLE src.f(i integer) SERVER srv",
        ])?
        .freeze();
        let old = FullName::with_schema("src", "f");
        let key = FullName::with_schema("dst", "f");
        let original = base.foreign_table(&key).unwrap().id();
        let replacement = base.foreign_table(&old).unwrap().id();
        assert_ne!(original, replacement);
        let leaf = schema_postgres(
            "ALTER TABLE branch ATTACH PARTITION dst.f FOR VALUES IN (1)",
            child(base.clone()),
        )?
        .freeze();
        let attached = schema_postgres(
            "ALTER TABLE p ATTACH PARTITION branch FOR VALUES IN (1)",
            child(leaf.clone()),
        )?
        .freeze();
        let removed = schema_postgres(
            "ALTER TABLE p DETACH PARTITION branch",
            child(attached.clone()),
        )?
        .freeze();
        let detached = schema_postgres(
            "ALTER TABLE branch DETACH PARTITION dst.f",
            child(removed.clone()),
        )?
        .freeze();
        let audit = test_helpers::name("audit");
        let clone = TriggerIdentity::postgres(&key, &audit);
        let immediate = TriggerIdentity::postgres(&test_helpers::name("branch"), &audit);
        let local_name = test_helpers::name("local_row");
        let local = TriggerIdentity::postgres(&key, &local_name);
        let stored_local_name = FullName::with_schema("src", "local_row");
        for (layer, linked, cloned) in [
            (&base, false, false),
            (&leaf, true, false),
            (&attached, true, true),
            (&removed, true, false),
            (&detached, false, false),
        ] {
            let binding = layer.foreign_table_binding(original).unwrap();
            assert_eq!(binding.name(), &key);
            assert_eq!(binding.definition().name(), &old);
            assert_eq!(binding.definition().partition_parent().is_some(), linked);
            assert_eq!(
                test_helpers::trigger_names(&test_helpers::ownership_test_layer(layer), &key)
                    .contains(&audit),
                cloned
            );
            assert!(
                test_helpers::trigger_names(&test_helpers::ownership_test_layer(layer), &key)
                    .contains(&stored_local_name),
                "linked={linked}, cloned={cloned}, names={:?}",
                test_helpers::trigger_names(&test_helpers::ownership_test_layer(layer), &key)
            );
            assert_eq!(layer.foreign_table(&old).unwrap().id(), replacement);
            assert!(
                test_helpers::trigger_names(&test_helpers::ownership_test_layer(layer), &old)
                    .is_empty()
            );
            let retained = layer.trigger(&local).unwrap();
            assert_eq!(retained.activation(), ActivationMode::Always);
            assert!(retained.partition_parent().is_none());
            assert_eq!(layer.trigger(&clone).is_some(), cloned);
        }
        let trigger = attached.trigger(&clone).unwrap();
        assert_eq!(trigger.identity().foreign_table_id(), Some(original));
        assert_eq!(
            trigger.partition_parent(),
            Some(attached.trigger(&immediate).unwrap().identity())
        );
        assert_eq!(trigger.activation(), ActivationMode::Replica);
        Ok(())
    }
}

impl SchemaFileContext {
    fn apply_partition_indexes(
        &mut self,
        child: &mut Table,
        plan: &PartitionIndexPlan,
    ) -> Result<(), AnalysisError> {
        for change in plan.changes() {
            if change.child() == child.id() {
                self.publish_partition_index(child, change.index(), change.action())?;
            } else {
                let Some((name, definition)) = self.get_table_by_id(change.child()) else {
                    return AnalysisError::raise_unexpected_none("validated partition descendant");
                };
                let name = name.clone();
                let mut descendant = definition.clone();
                self.publish_partition_index(&mut descendant, change.index(), change.action())?;
                self.inner.catalog.store_table(&name, &descendant);
            }
        }
        Ok(())
    }

    fn publish_partition_index(
        &mut self,
        child: &mut Table,
        index: &Index,
        action: &PartitionIndexAction,
    ) -> Result<(), AnalysisError> {
        match action {
            PartitionIndexAction::Attach => {
                child.set_partition_key_index(index);
                self.register_partition_index(index);
                self.inner.catalog.store_index(index);
            }
            PartitionIndexAction::Create(constraint) => {
                if let Some(key) = constraint {
                    child.record_declared_constraint(key)?;
                }
                self.store_created_index(index)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_partition_key_indexes {
    use crate::{
        context::{
            IndexInfoRead, ParseContext, TableInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        test_helpers::{self, apply_ownership_sql},
    };

    #[rstest::rstest]
    #[case::primary("PRIMARY KEY (id)")]
    #[case::unique("UNIQUE (id)")]
    fn reuses_child_key_on_attach(#[case] key: &str) -> testresult::TestResult {
        let base = test_helpers::schema(&[
            &format!(
                "CREATE TABLE p(id integer, CONSTRAINT parent_key {key}) PARTITION BY RANGE(id)"
            ),
            &format!("CREATE TABLE c(id integer NOT NULL, CONSTRAINT child_key {key})"),
        ])?
        .freeze();
        let parent_name = test_helpers::name("parent_key");
        let child_name = test_helpers::name("child_key");
        let child_table = test_helpers::name("c");
        let parent_id = base.get_index_impl(&parent_name).unwrap().id();
        let child_id = base.get_index_impl(&child_name).unwrap().id();
        assert_ne!(parent_id, child_id);

        let attached = apply_ownership_sql(
            test_helpers::child(&base),
            "ALTER TABLE p ATTACH PARTITION c DEFAULT",
        )?
        .into_context()
        .freeze();
        let detached = apply_ownership_sql(
            test_helpers::child(&attached),
            "ALTER TABLE p DETACH PARTITION c",
        )?
        .into_context()
        .freeze();

        for (layer, attachment) in [
            (&base, None),
            (&attached, Some(parent_id)),
            (&detached, None),
        ] {
            let table = layer.get_table_impl(&child_table).unwrap();
            let indexes = layer.indexes_for_table_id(table.id());
            assert_eq!(indexes.len(), 1);
            let child = indexes[0];
            assert_eq!(child.id(), child_id);
            assert_eq!(layer.get_index_impl(&child_name).unwrap().id(), child_id);
            assert_eq!(
                layer.get_index_by_id(parent_id).unwrap().name(),
                &parent_name
            );
            assert_eq!(layer.get_index_impl(&parent_name).unwrap().id(), parent_id);
            assert_eq!(child.owning_constraint(), Some("child_key"));
            let declared = table.declared_indexes(&child_table)?;
            assert_eq!(declared.len(), 1);
            assert_eq!(declared[0].id(), child_id);
            assert_eq!(declared[0].name(), &child_name);
            assert_eq!(declared[0].partition_parent(), attachment.as_ref());
            assert_eq!(child.partition_parent(), attachment.as_ref());
            let index_identity = DependencyIdentity::Index(child_id);
            let targets = layer.dependency_targets(&index_identity);
            assert!(targets.contains(&DependencyIdentity::Constraint(
                table.id(),
                "child_key".into()
            )));
            assert_eq!(
                targets.contains(&DependencyIdentity::Index(parent_id)),
                attachment.is_some()
            );
        }
        Ok(())
    }

    #[test]
    fn attach_creates_a_primary_key_when_child_has_only_a_unique_key() -> testresult::TestResult {
        let base = test_helpers::schema(&[
            "CREATE TABLE p(id integer CONSTRAINT parent_key PRIMARY KEY) PARTITION BY RANGE(id)",
            "CREATE TABLE c(id integer NOT NULL CONSTRAINT child_unique UNIQUE)",
        ])?
        .freeze();
        let unique_name = test_helpers::name("child_unique");
        let parent_id = base
            .get_index_impl(&test_helpers::name("parent_key"))
            .unwrap()
            .id();
        let unique_id = base.get_index_impl(&unique_name).unwrap().id();
        let attached = apply_ownership_sql(
            test_helpers::child(&base),
            "ALTER TABLE p ATTACH PARTITION c DEFAULT",
        )?
        .into_context();

        let unique = attached.get_index_impl(&unique_name).unwrap();
        assert_eq!(unique.id(), unique_id);
        assert_eq!(unique.partition_parent(), None);
        let primary = attached
            .get_index_impl(&test_helpers::name("c_pkey"))
            .unwrap();
        assert_eq!(primary.partition_parent(), Some(&parent_id));
        let child_name = test_helpers::name("c");
        let child = attached.get_table_impl(&child_name).unwrap();
        let declared = child.declared_indexes(&child_name)?;
        assert_eq!(declared.len(), 2);
        assert!(
            declared
                .iter()
                .any(|index| index.id() == primary.id() && index.name() == primary.name())
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::primary(
        "PRIMARY KEY (id)",
        "REFERENCES p",
        "c_pkey",
        "ALTER TABLE p RENAME CONSTRAINT parent_key TO renamed_key"
    )]
    #[case::unique(
        "UNIQUE (id)",
        "REFERENCES p(id)",
        "c_id_key",
        "ALTER INDEX parent_key RENAME TO renamed_key"
    )]
    fn keeps_parent_and_partition_key_identities(
        #[case] key: &str,
        #[case] reference: &str,
        #[case] child_name: &str,
        #[case] rename: &str,
    ) -> testresult::TestResult {
        let parent_name = test_helpers::name("parent_key");
        let child_name = test_helpers::name(child_name);
        let renamed = test_helpers::name("renamed_key");
        let p = test_helpers::name("p");
        let c = test_helpers::name("c");
        let base = test_helpers::schema(&[&format!(
            "CREATE TABLE p(id integer, CONSTRAINT parent_key {key}) PARTITION BY RANGE(id)"
        )])?
        .freeze();
        let parent_id = base.get_index_impl(&parent_name).unwrap().id();
        let partition = apply_ownership_sql(
            test_helpers::child(&base),
            "CREATE TABLE c PARTITION OF p DEFAULT",
        )?
        .into_context()
        .freeze();
        let fk = format!("CREATE TABLE r(id integer, CONSTRAINT fk FOREIGN KEY (id) {reference})");
        let context = apply_ownership_sql(test_helpers::child(&partition), &fk)?.into_context();
        let referencing = context.get_table_impl(&test_helpers::name("r")).unwrap();
        let fk = referencing.foreign_keys().next().unwrap();
        assert_eq!(fk.supporting_index_id(), Some(parent_id));
        let fk_identity = DependencyIdentity::Constraint(referencing.id(), "fk".into());
        let child_id = partition.get_index_impl(&child_name).unwrap().id();
        assert_ne!(parent_id, child_id);

        let after = apply_ownership_sql(context, rename)?
            .into_context()
            .freeze();
        for (layer, owner) in [(&partition, &parent_name), (&after, &renamed)] {
            let parent = layer.get_index_by_id(parent_id).unwrap();
            let child = layer.get_index_by_id(child_id).unwrap();
            assert_eq!(layer.get_index_impl(owner).unwrap().id(), parent_id);
            assert_eq!(layer.get_index_impl(&child_name).unwrap().id(), child_id);
            assert_eq!(parent.owning_constraint(), Some(owner.name().as_str()));
            assert_eq!(child.owning_constraint(), Some(child_name.name().as_str()));
            assert_eq!(child.partition_parent(), Some(&parent_id));
            let table = layer.get_table_impl(&c).unwrap();
            assert_eq!(layer.indexes_for_table_id(table.id()).len(), 1);
            for (index, table, name) in [(parent_id, &p, owner), (child_id, &c, &child_name)] {
                let table = layer.get_table_impl(table).unwrap();
                let declared = table.declared_indexes(table.name().full_name())?;
                assert_eq!(declared.len(), 1);
                assert_eq!(declared[0].id(), index);
                let constraint =
                    DependencyIdentity::Constraint(table.id(), name.name().as_str().into());
                assert!(
                    layer
                        .dependency_targets(&DependencyIdentity::Index(index))
                        .contains(&constraint)
                );
            }
            assert!(
                layer
                    .dependency_targets(&DependencyIdentity::Index(child_id))
                    .contains(&DependencyIdentity::Index(parent_id))
            );
        }
        assert!(base.get_index_by_id(child_id).is_none());
        assert!(after.get_index_impl(&parent_name).is_none());
        assert!(
            after
                .dependency_targets(&fk_identity)
                .contains(&DependencyIdentity::Index(parent_id))
        );
        Ok(())
    }
}

impl SchemaFileContext {
    fn sync_associations(&mut self, table: &Table, previous: Option<&Table>) {
        let child = DependencyIdentity::Table(table.id());
        let old = previous.map_or(&[][..], Table::parents);
        let kind = if table.is_partition() || previous.is_some_and(Table::is_partition) {
            self.inner
                .catalog
                .sync_partitions(&child, old, table.parents());
            DependencyKind::Owned
        } else {
            self.inner
                .catalog
                .sync_inheritance(&child, old, table.parents());
            DependencyKind::Normal
        };
        let action = DependentTable::registration(table.id(), kind);
        for parent in old {
            if !table.parents().contains(parent) {
                self.unregister_dependency(parent, &child);
            }
        }
        for parent in table.parents() {
            if !old.contains(parent) {
                self.register_dependency(parent.clone(), action.clone());
            }
        }
        let type_target = |table: Option<&Table>| {
            self.inner
                .catalog
                .catalog_type_dependency(table?.of_type()?)
        };
        let old_type = type_target(previous);
        let new_type = type_target(Some(table));
        if old_type != new_type {
            if let Some(target) = old_type
                && !table.partition_modifier_dependencies().contains(&target)
            {
                self.unregister_dependency(&target, &child);
            }
            if let Some(target) = new_type {
                self.register_dependency(target, action);
            }
        }
    }

    fn sync_table_method(&mut self, table: &Table, previous: Option<&str>) {
        if previous == table.access_method() {
            return;
        }
        if let Some(method) = previous {
            self.unregister_dependency(
                &DependencyIdentity::AccessMethod(method.to_owned()),
                &DependencyIdentity::Table(table.id()),
            );
        }
        if let Some(method) = table.access_method() {
            self.register_dependency(
                DependencyIdentity::AccessMethod(method.to_owned()),
                DependentTable::registration(table.id(), DependencyKind::Normal),
            );
        }
    }

    fn apply_table_schema_move(
        &mut self,
        statement: &AlterTable,
        destination: &FullName,
    ) -> Result<(), AnalysisError> {
        let plan = statement.schema_move().expect("validated schema move");
        let id = statement.table_id().expect("bound table");
        let (original, definition) = self.get_table_by_id(id).expect("validated table");
        let original = original.clone();
        let mut table = definition.clone();
        table.stage_alter(statement)?;
        let row = *plan.row();
        let catalog = &mut self.inner.catalog;
        catalog.rekey_table(&original, destination)?;
        let namespace = DependencyIdentity::Schema(
            original
                .schema()
                .expect("qualified table")
                .as_str()
                .to_owned(),
        );
        catalog.unregister_dependency(&namespace, &DependencyIdentity::Table(id));
        catalog.register_namespace(
            destination,
            DependentTable::registration(id, DependencyKind::Normal),
        );
        catalog.renamed_relations.insert(original.clone());

        catalog.store_table(destination, &table);
        catalog.types.rekey(&original, destination)?;
        if let Some(array) = plan.array() {
            catalog.generated_arrays.insert(row, array.clone());
        }
        for (_, old, new) in plan.indexes() {
            catalog.renamed_relations.insert(old.clone());
            catalog.relocate_index(old, new)?;
        }
        for (id, old, new) in plan.sequences() {
            let sequence = catalog
                .get_sequence_by_id(*id)
                .expect("bound sequence")
                .1
                .clone();
            catalog.relocate_sequence(old, new, &sequence)?;
        }
        for kind in [ObjectKind::TABLE, ObjectKind::TYPE] {
            catalog.rename_extension_member(kind, &original, destination);
        }
        Ok(())
    }

    fn rename_constraint_owner(
        &mut self,
        statement: &AlterTable,
        owner: &DependencyIdentity,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        match owner {
            DependencyIdentity::Table(id) => self.rename_table_constraint(statement, *id, old, new),
            DependencyIdentity::ForeignTable(id) => self.rename_foreign_check(*id, old, new),
            _ => AnalysisError::raise_unexpected_input("constraint owner"),
        }
    }
    fn rename_foreign_check(
        &mut self,
        id: ForeignTableId,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        let Some(binding) = self.foreign_table_binding(id) else {
            return AnalysisError::raise_unexpected_none("foreign CHECK owner");
        };
        let key = binding.name().clone();
        let mut child = binding.definition().clone();
        child.rename_check(old, new)?;
        self.inner.catalog.foreign_tables.insert(&key, child);
        Ok(())
    }

    fn prepare_alter_table(
        &mut self,
        alter_table: &AlterTable,
        history: Option<&AlterTable>,
    ) -> Result<(), AlterTableApplicationError> {
        if let Some(destination) = alter_table.rename_destination() {
            if alter_table.schema_move().is_some() {
                return self
                    .apply_table_schema_move(alter_table, destination.full_name())
                    .map_err(Into::into);
            }
            return self
                .apply_table_rename(alter_table, destination)
                .map_err(Into::into);
        }
        if let Some(AlterObjSubCommand::RenameConstraint(old, new, tables, index)) =
            alter_table.constraint_rename()
        {
            self.apply_constraint_rename(alter_table, old, new, tables, index.as_deref())?;
            return Ok(());
        }
        if let Some(rename) = alter_table.column_rename_change() {
            return self
                .apply_column_rename(alter_table, rename, history)
                .map_err(Into::into);
        }
        let table_name = alter_table.table();
        let table = if let Some(id) = alter_table.table_id() {
            self.get_table_by_id(id)
                .map(|(name, definition)| (name.clone(), definition.clone()))
        } else {
            self.table_for_update(table_name)
        };
        let Some((key, mut table)) = table else {
            self.report_analysis_problem(AnalysisProblem::table_not_found(table_name))?;
            return Err(AlterTableApplicationError::Rejected);
        };

        if alter_table
            .commands()
            .iter()
            .any(|command| command.column_drop().is_some())
        {
            self.apply_column_dependents(table.id(), alter_table)?;
            if let Some(updated) = self.get_table_impl(&key) {
                table = updated.clone();
            }
        }
        if alter_table.has_constraint_changes() {
            self.apply_registered_constraint_removals(table.id(), alter_table)?;
            if let Some(updated) = self.get_table_impl(&key) {
                table = updated.clone();
            }
        }

        if alter_table.addition_indexes().is_none()
            && let Some(name) = alter_table.conflicting_constraint(&table)
        {
            self.report_analysis_problem(AnalysisProblem::creation(CreationProblem::constraint(
                &key,
                &FullName::from_local_name(&name),
                &self.creation_span(),
            )))?;
            return Err(AlterTableApplicationError::Rejected);
        }
        if self.apply_index_adoptions(alter_table)? {
            // Rekey references on existing rows of the catalog before staging
            // new constraints, which may use a name freed by an adoption.
            table = self.get_table_impl(&key).cloned().ok_or_else(|| {
                AnalysisError::unexpected_input_error("adopted index target table")
            })?;
        }
        let mut previous_table = table.clone();
        for command in alter_table.commands() {
            if let AlterObjSubCommand::ChangeConstraint(change) = command
                && change.outcome() == ConstraintChangeOutcome::Valid
                && matches!(change.action(), ConstraintAction::Drop(_))
            {
                previous_table.apply_constraint_change(change);
            }
        }
        table.stage_alter_pass(alter_table, history)?;
        if table.parents().len() < previous_table.parents().len()
            && let Some(mut origins) = table.origins().cloned()
        {
            origins.retain_sources(table.parents(), self);
            table.set_origins(&origins);
        }
        table.name_explicit_not_null_constraints(self, &key);
        if alter_table.adds_primary_key() {
            table.retain_primary_key_not_null_names(self, &key)?;
        }
        self.apply_alter_table_effects(alter_table, &key, &mut table, &previous_table)?;
        Ok(())
    }

    fn apply_constraint_rename(
        &mut self,
        alter_table: &AlterTable,
        old: &ConstraintName,
        new: &ConstraintName,
        tables: &[DependencyIdentity],
        index: Option<&IndexRename>,
    ) -> Result<(), AnalysisError> {
        if let Some(index) = index {
            let original = self
                .index_name_by_id(index.id())
                .cloned()
                .ok_or_else(|| AnalysisError::unexpected_input_error("constraint index"))?;
            let replacement = self
                .get_index_impl(&original)
                .ok_or_else(|| AnalysisError::unexpected_input_error("constraint index"))?
                .clone()
                .with_name(index.destination());
            self.apply_index_rename(&original, &replacement)?;
        } else {
            for id in tables {
                self.rename_constraint_owner(alter_table, id, old, new)?;
            }
        }
        Ok(())
    }

    fn apply_alter_table_effects(
        &mut self,
        alter_table: &AlterTable,
        key: &FullName,
        table: &mut Table,
        previous_table: &Table,
    ) -> Result<(), AlterTableApplicationError> {
        let indexes = self.alter_indexes(alter_table, key)?;
        table.record_added_sequences(alter_table.addition_sequences());
        self.apply_activation_effects(alter_table)?;
        if self.dialect() == Dialect::postgres() {
            self.apply_partition_changes(table, alter_table)?;
            self.sync_associations(table, Some(previous_table));
            self.sync_table_method(table, previous_table.access_method());
            self.inner.catalog.update_column_types(
                table.id(),
                previous_table.declared_columns(),
                table.declared_columns(),
            );
        }
        self.inner
            .catalog
            .sync_table_expression_dependencies(table, previous_table)?;
        self.inner.catalog.store_table(key, table);
        self.inner.catalog.sync_relation_tablespace(
            DependencyIdentity::Table(table.id()),
            previous_table.resolved_tablespace(),
            table.resolved_tablespace(),
        );
        if let Some(owner) = alter_table.applied_owner() {
            self.change_dependent_sequence_owners(&TableName::from(key.clone()), owner);
        }
        for index in indexes {
            let mut index = Index::from_create_index(&index, self);
            index.record_creation(Some(alter_table.get_source_path_with_span()));
            self.store_created_index(&index)?;
        }
        for sequence in alter_table.addition_sequences() {
            let installed = Sequence::from_create_sequence(sequence, self);
            self.inner
                .catalog
                .store_sequence(sequence.name(), &installed);
        }
        self.apply_registered_constraint_changes(alter_table, table.id())?;
        self.register_new_foreign_keys(table, Some(previous_table));
        Ok(())
    }
}

#[cfg(test)]
mod test_index_adoption {
    use crate::context::{TableInfoRead, dependency::DependencyInfoRead};
    use std::path::Path;

    use crate::{
        context::{IndexInfoRead, ParseContext, dependency::DependencyIdentity},
        names::{ColumnName, FullName, TableName},
        sem::ReplicaIdentity,
        test_helpers::{
            apply_located_ownership_sql, apply_ownership_sql, ownership_context, schema_layer,
        },
    };

    #[rstest::rstest]
    #[case::complete_empty(false, false, "adopted")]
    #[case::complete_history(true, false, "adopted")]
    #[case::incomplete_history(true, true, "adopted")]
    #[case::same_name(false, false, "original")]
    fn adoption_preserves_index_definition_and_history(
        #[case] alter: bool,
        #[case] incomplete: bool,
        #[case] constraint: &str,
    ) -> testresult::TestResult {
        let base = ownership_context().freeze();
        let mut context = schema_layer(Path::new("index.sql"), &base);
        let create = "CREATE UNIQUE INDEX original ON items(id) INCLUDE(payload)";
        let set = "ALTER INDEX original SET (fillfactor = 85)";
        let reset = "ALTER INDEX original SET (deduplicate_items = off)";
        let table = "CREATE TABLE items(id int4, payload int4)";
        context = apply_located_ownership_sql(context, table, table)?;
        let sql = format!("-- café\n{create};\n{set};\n{reset};");
        context = apply_located_ownership_sql(context, &sql, create)?;
        if alter {
            context = apply_located_ownership_sql(context, &sql, set)?;
            context = apply_located_ownership_sql(context, &sql, reset)?;
        }
        let original = FullName::with_schema("public", "original");
        if incomplete {
            let mut index = context.get_index_impl(&original).unwrap().clone();
            index.record_alteration(None);
            context.store_created_index(&index)?;
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let parent = context.freeze();
        let child = schema_layer(Path::new("adopt.sql"), &parent);
        let adoption = format!(
            "ALTER TABLE items ADD CONSTRAINT {constraint} PRIMARY KEY USING INDEX original DEFERRABLE"
        );
        let context = apply_located_ownership_sql(child, &adoption, &adoption)?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());

        let adopted = FullName::with_schema("public", constraint);
        let table = TableName::from(FullName::with_schema("public", "items"));
        let original_index = parent.get_index_impl(&original).unwrap();
        let adopted_index = context.get_index_impl(&adopted).unwrap();
        if original != adopted {
            assert!(context.get_index_impl(&original).is_none());
        }
        let owner = original_index.target().table_id().unwrap();
        let dependencies =
            context.dependency_targets(&DependencyIdentity::Index(original_index.id()));
        assert!(dependencies.contains(&DependencyIdentity::Constraint(owner, constraint.into())));
        assert!(dependencies.contains(&DependencyIdentity::Table(owner)));
        let indexes = context.indexes_for_table(&table);
        assert_eq!(indexes.len(), 1);
        assert_eq!(indexes[0].id(), adopted_index.id());
        assert_eq!(original_index.id(), adopted_index.id());
        assert_eq!(
            context.index_name_by_id(original_index.id()),
            Some(&adopted)
        );
        assert_eq!(original_index.owning_constraint(), None);
        assert_eq!(adopted_index.owning_constraint(), Some(constraint));
        assert!(!adopted_index.is_immediate());
        assert_eq!(
            adopted_index.storage_parameter("fillfactor"),
            original_index.storage_parameter("fillfactor")
        );
        let location = adopted_index.creation_location().unwrap();
        assert_eq!(location.source_path(), Path::new("index.sql"));
        assert_eq!(location.span().offset(), "-- café\n".len());
        assert_eq!(location.span().len(), create.len());
        assert_eq!(adopted_index.alter_history_complete(), !incomplete);
        let history = adopted_index.applied_alter_locations();
        assert_eq!(history.len(), if alter { 2 } else { 0 });
        for (location, statement) in history.iter().zip([set, reset]) {
            assert_eq!(location.source_path(), Path::new("index.sql"));
            assert_eq!(location.span().offset(), sql.find(statement).unwrap());
            assert_eq!(location.span().len(), statement.len());
        }
        Ok(())
    }

    #[test]
    fn adoption_moves_dependents_and_drop_follows_ownership() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE TABLE items(id int4 NOT NULL, payload int4)",
            "CREATE UNIQUE INDEX original ON items(id)",
            "CREATE UNIQUE INDEX second ON items(payload)",
            "CREATE TABLE child(item_id int4 CONSTRAINT child_fk REFERENCES items(id))",
            "ALTER TABLE items REPLICA IDENTITY USING INDEX original",
            "ALTER TABLE items ADD CONSTRAINT adopted UNIQUE USING INDEX original,
                               ADD CONSTRAINT original UNIQUE USING INDEX second",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
            assert!(
                context.problems().is_empty(),
                "{sql}: {:?}",
                context.problems()
            );
        }
        let adopted = FullName::with_schema("public", "adopted");
        let table = TableName::from(FullName::with_schema("public", "items"));
        let child = TableName::from(FullName::with_schema("public", "child"));
        assert_eq!(
            context.get_table(&table).unwrap().replica_identity(),
            &ReplicaIdentity::using_index(Some(&adopted))
        );
        assert_eq!(
            context
                .get_table(&child)
                .unwrap()
                .catalog_inline_foreign_keys()
                .next()
                .unwrap()
                .supporting_index(),
            Some(&adopted)
        );
        let context =
            apply_ownership_sql(context, "ALTER TABLE items DROP CONSTRAINT adopted CASCADE")?
                .into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.get_index_impl(&adopted).is_none());
        let reused = context
            .get_index_impl(&FullName::with_schema("public", "original"))
            .unwrap();
        assert_eq!(
            reused.key_column_names().next().unwrap().as_str(),
            "payload"
        );
        assert!(
            context
                .get_table(&child)
                .unwrap()
                .catalog_inline_foreign_keys()
                .next()
                .is_none()
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::rejected_sibling(
        "CREATE UNIQUE INDEX original ON items(id)",
        "ALTER TABLE items ADD CONSTRAINT adopted PRIMARY KEY USING INDEX original, ADD COLUMN id int4"
    )]
    #[case::repeated_key(
        "CREATE UNIQUE INDEX original ON items(id, id)",
        "ALTER TABLE items ADD CONSTRAINT adopted PRIMARY KEY USING INDEX original"
    )]
    fn rejected_adoption_leaves_index_unowned(
        #[case] create_index: &str,
        #[case] alter_table: &str,
    ) -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TABLE items(id int4)")?.into_context();
        let context = apply_ownership_sql(context, create_index)?.into_context();
        let context = apply_ownership_sql(context, alter_table)?.into_context();
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        let original = FullName::with_schema("public", "original");
        let adopted = FullName::with_schema("public", "adopted");
        let table = TableName::from(FullName::with_schema("public", "items"));
        assert_eq!(
            context
                .get_index_impl(&original)
                .unwrap()
                .owning_constraint(),
            None
        );
        assert!(context.get_index_impl(&adopted).is_none());
        let table = context.get_table(&table).unwrap();
        assert!(table.primary_key_columns().is_empty());
        assert_ne!(
            table
                .get_column_def(&ColumnName::from("id"))
                .unwrap()
                .is_not_null(),
            Some(true)
        );
        Ok(())
    }
}

impl SchemaFileContext {
    fn alter_layer(&self) -> Self {
        let parent = &self.inner;
        let mut layer = Self::from_source(
            parent.catalog.sql_source_file.clone(),
            &parent.catalog.shared_base(),
            &parent.catalog.args,
            &parent.catalog.metadata,
        );
        layer
            .inner
            .parameter_type_hints
            .clone_from(&parent.parameter_type_hints);
        layer.inner.catalog.source = parent.catalog.source.clone();
        layer
            .inner
            .catalog
            .variables
            .clone_from(&parent.catalog.variables);
        layer
            .inner
            .project_metadata
            .clone_from(&parent.project_metadata);
        layer
            .inner
            .lint_configuration
            .clone_from(&parent.lint_configuration);
        layer.inner.active_extension_id = parent.active_extension_id;
        layer.inner.statement_span = parent.statement_span;
        layer.inner.builtin_snapshot = parent.builtin_snapshot;
        layer
            .inner
            .diagnostic_source
            .clone_from(&parent.diagnostic_source);
        layer
    }

    pub(crate) fn validate_alter_pass(
        &mut self,
        statement: &AlterTable,
    ) -> Result<(), AlterTableApplicationError> {
        statement.validate_analysis()?;
        if !statement.is_no_op() {
            self.prepare_alter_table(statement, Some(statement))?;
            for change in statement.descendants() {
                if let DescendantChange::Ordinary(child) = change {
                    self.validate_alter_pass(child)?;
                } else {
                    self.publish_descendants(std::slice::from_ref(change), Some(statement))?;
                }
            }
            if let Some(id) = statement.table_id()
                && let Some((_, table)) = self.get_table_by_id(id)
                && let Some(message) = table.partition_check_conflict(self)?
            {
                self.report_analysis_problem(AnalysisProblem::query_analysis(
                    QueryAnalysisStage::Analysis,
                    &message,
                ))?;
                return Err(AlterTableApplicationError::Rejected);
            }
        }
        Ok(())
    }

    pub(crate) fn publish_descendants(
        &mut self,
        changes: &[DescendantChange],
        parent: Option<&AlterTable>,
    ) -> Result<(), AnalysisError> {
        for change in changes {
            match change {
                DescendantChange::Ordinary(table) => self.publish_ordinary_child(table),
                DescendantChange::Foreign(change) => self.publish_foreign_child(change)?,
                DescendantChange::Origins(id, origins) => self.publish_origins(id, origins),
                DescendantChange::Cause(id, source) => self.record_parent_alter(id, parent, source),
            }
        }
        Ok(())
    }

    fn publish_ordinary_child(&mut self, table: &AlterTable) {
        self.prepare_alter_table(table, None)
            .expect("validated descendant alteration");
    }

    fn publish_foreign_child(&mut self, change: &AlterForeignTable) -> Result<(), AnalysisError> {
        let AlterForeignTable::Apply(table, actions) = change else {
            unreachable!("validated foreign change")
        };
        self.publish_foreign_table(table.id(), actions)
    }

    fn update_ordinary_child(&mut self, id: TableId, update: impl FnOnce(&mut Table)) {
        let (name, table) = self.get_table_by_id(id).expect("validated descendant");
        let name = name.clone();
        let mut table = table.clone();
        update(&mut table);
        self.inner.catalog.store_table(&name, &table);
    }

    fn update_foreign_child(&mut self, id: ForeignTableId, update: impl FnOnce(&mut ForeignTable)) {
        let binding = self
            .foreign_table_binding(id)
            .expect("validated foreign descendant");
        let name = binding.name().clone();
        let mut table = binding.definition().clone();
        update(&mut table);
        self.inner.catalog.foreign_tables.insert(&name, table);
    }

    fn publish_origins(&mut self, id: &DependencyIdentity, origins: &InheritedDeclarations) {
        match id {
            DependencyIdentity::Table(id) => {
                self.update_ordinary_child(*id, |t| t.set_origins(origins))
            }
            DependencyIdentity::ForeignTable(id) => {
                self.update_foreign_child(*id, |t| t.set_origins(origins))
            }
            _ => unreachable!("inheritance relation"),
        }
    }

    fn record_parent_alter(
        &mut self,
        id: &DependencyIdentity,
        parent: Option<&AlterTable>,
        source: &SourcePathWithSpan,
    ) {
        match id {
            DependencyIdentity::Table(id) => self.update_ordinary_child(*id, |t| match parent {
                Some(statement) => t.record_cascade_source(statement),
                None => t.record_foreign_alter(source),
            }),
            DependencyIdentity::ForeignTable(id) => {
                self.update_foreign_child(*id, |t| t.record_inherited_alter(source))
            }
            _ => unreachable!("inheritance relation"),
        }
    }

    fn publish_alter(&mut self, statement: &AlterTable) {
        let mut history = Some(statement);
        for pass in statement.passes().iter().filter(|pass| !pass.is_no_op()) {
            self.prepare_alter_table(pass, history.take())
                .expect("validated ALTER TABLE failed during final application");
            self.publish_descendants(pass.descendants(), Some(statement))
                .expect("validated descendants");
        }
    }

    fn take_alter_diagnostics(&mut self, mut layer: Self) {
        self.inner.problems.append(&mut layer.inner.problems);
        self.inner
            .presentations
            .append(&mut layer.inner.presentations);
        self.inner.parameter_constraints = layer.inner.parameter_constraints;
    }
}

#[cfg(test)]
mod publication_tests {
    use crate::{
        ast::Dialect,
        context::{IndexInfoRead, TableInfoRead},
        names::FullName,
        sem::AlterTable,
        test_helpers,
    };

    #[test]
    fn validation_and_publication_share_the_new_index_identity() -> testresult::TestResult {
        let initial = test_helpers::postgres("CREATE TABLE t(a integer)")?;
        let sql = test_helpers::public_analysis_statement(
            "ALTER TABLE t DROP COLUMN IF EXISTS absent, ADD CONSTRAINT new_key UNIQUE (a), CLUSTER ON new_key",
            Dialect::postgres(),
        );
        let (ast, mut context) = AlterTable::analyze(&sql, initial)?.into_parts();
        let statement = ast.alter_table_statement().unwrap();
        assert!(statement.passes()[0].is_no_op());
        let name = FullName::with_schema("public", "new_key");
        let table = FullName::with_schema("public", "t");
        let mut layer = context.alter_layer();
        for pass in statement.passes() {
            layer.validate_alter_pass(pass)?;
        }
        let id = layer.get_index_impl(&name).unwrap().id();
        assert_eq!(
            layer.get_table_impl(&table).unwrap().clustered_on(),
            Some("new_key")
        );
        drop(layer);
        assert!(context.get_index_impl(&name).is_none());
        context.publish_alter(statement);
        assert_eq!(context.get_index_impl(&name).unwrap().id(), id);
        let result = context.get_table_impl(&table).unwrap();
        assert_eq!(result.clustered_on(), Some("new_key"));
        assert_eq!(result.alter_statements().len(), 1);
        Ok(())
    }

    #[test]
    #[should_panic(expected = "validated ALTER TABLE failed during final application")]
    fn publication_requires_the_validated_destination() {
        let initial = test_helpers::postgres("CREATE TABLE t(a integer)").unwrap();
        let sql = test_helpers::public_analysis_statement(
            "ALTER TABLE t ADD COLUMN b integer",
            Dialect::postgres(),
        );
        let (ast, context) = AlterTable::analyze(&sql, initial).unwrap().into_parts();
        let statement = ast.alter_table_statement().unwrap();
        context
            .alter_layer()
            .validate_alter_pass(statement)
            .unwrap();
        let mut wrong_destination =
            test_helpers::postgres("CREATE TABLE other(a integer)").unwrap();
        wrong_destination.publish_alter(statement);
    }
}

impl TableInfoWrite for SchemaFileContext {
    fn execute_table_alter(
        &mut self,
        request: TableAlterRequest<'_>,
    ) -> Result<SemAst, AnalysisError> {
        let mut layer = self.alter_layer();
        layer.begin_parameter_type_analysis();
        let result = request.analyze(&mut layer, self);
        let result = layer.finish_analysis(result);
        self.take_alter_diagnostics(layer);
        if request.publishes()
            && let Ok(SemAst::AlterTable(table)) = &result
            && table.validate_analysis().is_ok()
        {
            self.publish_alter(table);
        }
        if request.publishes()
            && let Ok(SemAst::AlterForeignTable(change)) = &result
            && let AlterForeignTable::Apply(table, actions) = change.as_ref()
        {
            self.publish_foreign_table(table.id(), actions)?;
        }
        result
    }

    #[tracing::instrument(skip(self))]
    fn apply_alter_table(
        &mut self,
        alter_table: &AlterTable,
    ) -> Result<AlterTableApplication, AlterTableApplicationError> {
        alter_table.validate_analysis()?;
        if alter_table.is_no_op() {
            return Ok(AlterTableApplication::NoOp);
        }

        let mut resolved = alter_table.clone();
        let mut layer = self.alter_layer();
        resolved.resolve_indexes(&mut layer)?;
        for pass in resolved.passes() {
            if let Err(error) = layer.validate_alter_pass(pass) {
                self.take_alter_diagnostics(layer);
                return Err(error);
            }
        }
        drop(layer);
        self.publish_alter(&resolved);
        Ok(AlterTableApplication::Applied)
    }

    fn apply_drop_table(mut self, drop_table: &DropTable) -> Result<Self, AnalysisError> {
        if drop_table.postgres_plan().is_some() {
            self.apply_postgres_table_drop(drop_table)?;
            return Ok(self);
        }
        let table_names = drop_table.table_names();
        for table_name in table_names {
            let target = expand_relation_search_path(&self, table_name.full_name(), |key| {
                Some((key.clone(), self.get_table_impl(key)?.id()))
            });
            let Some((key, id)) = target else {
                if !drop_table.if_exists() {
                    self.report_analysis_problem(AnalysisProblem::table_not_found(table_name))?;
                }
                continue;
            };
            let key = self.inner.catalog.relation_identity(&key);
            let Some(deletion) = self.inner.catalog.source.clone() else {
                return AnalysisError::raise_unexpected_none("table deletion source");
            };
            if self.dialect() == Dialect::sqlite() {
                let source = DependencyRemovalSource::from_sqlite_table_drop(&deletion);
                let owned = DependencyDropAnalysis::default()
                    .resolve_owned(&self, &[DependencyIdentity::Table(id)])?;
                self.apply_dependency_removals(&owned, source)?;
                self.remove_sqlite_table_indexes(id, &deletion)?;
            }
            self.inner.catalog.tables.remove(&key, id, deletion);
            self.inner.catalog.renamed_relations.insert(key);
        }
        Ok(self)
    }

    fn register_created_table_dependencies(
        &mut self,
        name: &FullName,
        table: &Table,
        partition_indexes: &PartitionIndexPlan,
    ) -> Result<(), AnalysisError> {
        self.inner.catalog.register_created_expressions(name)?;
        self.register_new_foreign_keys(table, None);
        self.resolve_pending_sqlite_foreign_keys(name, table.id())?;
        if self.dialect() == Dialect::postgres() {
            self.sync_associations(table, None);
            if let Some(DependencyIdentity::Table(parent)) = table.partition_parent()
                && let Some((_, parent)) = self.get_table_by_id(*parent)
            {
                let parent = parent.clone();
                let mut child = self
                    .get_table_impl(name)
                    .expect("created partition")
                    .clone();
                self.partition_objects(&parent, &mut child, true, partition_indexes, None)?;
                self.inner.catalog.store_table(name, &child);
            }
            self.sync_table_method(table, None);
            for target in table.partition_modifier_dependencies() {
                self.register_dependency(
                    target,
                    DependentTable::registration(table.id(), DependencyKind::Normal),
                );
            }
            self.inner.catalog.register_table_column_types(table);
        }
        Ok(())
    }

    fn insert_create_table(&mut self, name: &FullName, create_table: &Table) {
        self.inner.catalog.store_table(name, create_table);
        self.inner.catalog.register_namespace(
            name,
            DependentTable::registration(create_table.id(), DependencyKind::Normal),
        );
        self.record_named_extension_member(ObjectKind::TABLE, name);
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod test_sqlite_drop_owned_triggers {
    use crate::{
        context::{
            ParseContext, TriggerInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::FullName,
        sem::TriggerIdentity,
        test_helpers::{schema_creation_child, sqlite, sqlite_schema},
    };
    use std::sync::Arc;

    #[test]
    fn sqlite_drop_owner_removes_only_its_triggers() -> testresult::TestResult {
        let statements = [
            "CREATE TABLE events(id)",
            "CREATE TABLE other(id)",
            "CREATE TRIGGER audit AFTER INSERT ON events BEGIN SELECT 1; END",
            "CREATE TRIGGER keep AFTER INSERT ON other BEGIN SELECT 1; END",
        ];
        let oracle = ::rusqlite::Connection::open_in_memory()?;
        for sql in statements {
            oracle.execute_batch(sql)?;
        }
        oracle.execute_batch("DROP TABLE events")?;
        let count: i64 = oracle.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger' AND name = 'audit'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 0);
        let context = sqlite_schema(&statements)?;
        let audit = TriggerIdentity::sqlite(&FullName::with_schema("main", "audit"));
        let keep = TriggerIdentity::sqlite(&FullName::with_schema("main", "keep"));
        let parent = context.freeze();
        let child =
            sqlite(schema_creation_child(parent.clone()), "DROP TABLE events")?.into_context();
        assert!(child.trigger(&audit).is_none());
        assert!(child.trigger(&keep).is_some());
        assert!(
            child
                .dependency_targets(&DependencyIdentity::Trigger(Arc::new(audit.clone())))
                .is_empty()
        );
        assert!(parent.trigger(&audit).is_some());
        Ok(())
    }
}

#[cfg(test)]
mod partition_dependencies {
    use crate::{
        context::{ParseContext, SearchPathWrite, TableInfoRead},
        names::{FullName, SchemaName},
        sem::PgBuiltInType,
        test_helpers,
        test_helpers::{Masters, collation_removal_context},
    };

    #[test]
    fn partition_collation_removal() -> testresult::TestResult {
        let context = test_helpers::apply(
            collation_removal_context(),
            "CREATE COLLATION public.part_locale (locale='C');
             CREATE TABLE public.p (i text) PARTITION BY RANGE(i COLLATE public.part_locale);",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let frozen = context.freeze();
        let name = FullName::with_schema("public", "p");
        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(frozen.clone()),
            "DROP COLLATION public.part_locale RESTRICT;",
        )?;
        assert_eq!(restricted.problems().len(), 1);
        assert!(restricted.get_table_impl(&name).is_some());
        let removed = test_helpers::apply(
            test_helpers::schema_creation_child(frozen.clone()),
            "DROP COLLATION public.part_locale CASCADE;",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.get_table_impl(&name).is_none());
        assert!(frozen.get_table_impl(&name).is_some());
        Ok(())
    }

    #[test]
    fn partition_operator_class_removal() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let mut context=test_helpers::apply(context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);")?;
        context.enter_extension_script("part_probe", Some("public"));
        let installed = test_helpers::apply(
            context,
            "CREATE OPERATOR CLASS public.part_ops FOR TYPE integer USING btree AS OPERATOR 3 === (integer, integer);",
        )?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let project = test_helpers::apply(
            test_helpers::schema_creation_child(installed.freeze()),
            "CREATE TABLE public.p(i integer) PARTITION BY RANGE(i public.part_ops);",
        )?;
        assert!(project.problems().is_empty(), "{:?}", project.problems());
        let frozen = project.freeze();
        let name = FullName::with_schema("public", "p");
        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(frozen.clone()),
            "DROP EXTENSION part_probe RESTRICT;",
        )?;
        assert_eq!(restricted.problems().len(), 1);
        assert!(restricted.get_table_impl(&name).is_some());
        let removed = test_helpers::apply(
            test_helpers::schema_creation_child(frozen.clone()),
            "DROP EXTENSION part_probe CASCADE;",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.get_table_impl(&name).is_none());
        assert!(frozen.get_table_impl(&name).is_some());
        Ok(())
    }
}

#[cfg(test)]
mod alter_table_application_tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::{
            AlterTableApplication, AlterTableApplicationError, IndexInfoRead, ParseContext,
            RuleInfoRead, RuleInfoWrite, TableInfoRead, TableInfoWrite,
            dependency::DependencyInfoRead,
        },
        names::FullName,
        sem::{ActivationMode, AlterTable, RuleIdentity},
        test_helpers,
        test_helpers::source_span,
    };

    #[test]
    fn successful_application_and_conditional_skip_have_distinct_history() -> testresult::TestResult
    {
        let initial = test_helpers::postgres("CREATE TABLE t(a integer)")?;
        let table_name = FullName::with_schema("public", "t");
        let skip = test_helpers::public_analysis_statement(
            "ALTER TABLE t DROP COLUMN IF EXISTS absent",
            Dialect::postgres(),
        );
        let (skip, mut context) = AlterTable::analyze(&skip, initial)?.into_parts();
        assert_eq!(
            context.apply_alter_table(skip.alter_table_statement().unwrap())?,
            AlterTableApplication::NoOp
        );
        assert!(
            context
                .get_table_impl(&table_name)
                .unwrap()
                .alter_statements()
                .is_empty()
        );

        let addition = test_helpers::public_analysis_statement(
            "ALTER TABLE t ADD COLUMN b integer",
            Dialect::postgres(),
        );
        let (addition, mut context) = AlterTable::analyze(&addition, context)?.into_parts();
        assert_eq!(
            context.apply_alter_table(addition.alter_table_statement().unwrap())?,
            AlterTableApplication::Applied
        );
        assert_eq!(
            context
                .get_table_impl(&table_name)
                .unwrap()
                .alter_statements()
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn rejected_partition_preserves_both_directions_without_diagnostics() -> testresult::TestResult
    {
        use crate::{
            context::dependency::DependencyIdentity, sem::TableAlterRequest, test_helpers,
        };
        let mut context = test_helpers::apply(
            test_helpers::serial_context(),
            "CREATE TABLE p(a integer) PARTITION BY LIST(a); CREATE TABLE c(a integer);",
        )?;
        let name = FullName::with_schema("public", "c");
        let parent = DependencyIdentity::Table(
            context
                .get_table_impl(&FullName::with_schema("public", "p"))
                .unwrap()
                .id(),
        );
        let child = DependencyIdentity::Table(context.get_table_impl(&name).unwrap().id());
        let statement = test_helpers::public_analysis_statement(
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES FROM (1) TO (3)",
            Dialect::postgres(),
        );
        let StatementNode::AlterRelation(syntax) = statement.node() else {
            panic!("ALTER TABLE");
        };
        let mut layer = context.alter_layer();
        layer.begin_parameter_type_analysis();
        let source = source_span();
        let request = TableAlterRequest::new(syntax, Some(&source), false);
        let ast = request.analyze(&mut layer, &context)?;
        assert!(!layer.analysis_state_mut().take_problems().is_empty());
        let ast = layer.finish_analysis(Ok(ast))?;
        drop(layer);
        assert!(matches!(
            context.apply_alter_table(ast.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Rejected)
        ));
        assert!(context.get_table_impl(&name).unwrap().parents().is_empty());
        assert!(context.partition_children(&parent).is_empty());
        assert!(!context.dependency_targets(&child).contains(&parent));
        Ok(())
    }

    #[test]
    fn rejected_inheritance_preserves_both_directions_without_diagnostics() -> testresult::TestResult
    {
        use crate::{context::dependency::DependencyIdentity, sem::TableAlterRequest};
        let mut context = test_helpers::apply(
            test_helpers::serial_context(),
            "CREATE TABLE p(a integer); CREATE TABLE c(a integer);",
        )?;
        let name = FullName::with_schema("public", "c");
        let parent = DependencyIdentity::Table(
            context
                .get_table_impl(&FullName::with_schema("public", "p"))
                .unwrap()
                .id(),
        );
        let child = DependencyIdentity::Table(context.get_table_impl(&name).unwrap().id());
        let statement = test_helpers::public_analysis_statement(
            "ALTER TABLE c INHERIT p, INHERIT p",
            Dialect::postgres(),
        );
        let StatementNode::AlterRelation(syntax) = statement.node() else {
            panic!("ALTER TABLE");
        };
        let mut layer = context.alter_layer();
        layer.begin_parameter_type_analysis();
        let source = source_span();
        let request = TableAlterRequest::new(syntax, Some(&source), false);
        let ast = request.analyze(&mut layer, &context)?;
        assert!(!layer.analysis_state_mut().take_problems().is_empty());
        let ast = layer.finish_analysis(Ok(ast))?;
        drop(layer);
        assert!(matches!(
            context.apply_alter_table(ast.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Rejected)
        ));
        assert!(context.get_table_impl(&name).unwrap().parents().is_empty());
        assert!(context.inheritance_children(&parent).is_empty());
        assert!(!context.dependency_targets(&child).contains(&parent));
        Ok(())
    }

    #[rstest::rstest]
    #[case::type_mismatch("a SET DEFAULT true")]
    #[case::identity_set("id SET DEFAULT 1")]
    #[case::identity_drop("id DROP DEFAULT")]
    #[case::generated_set("g SET DEFAULT 1")]
    #[case::generated_drop("g DROP DEFAULT")]
    fn rejected_default_preserves_catalog_without_diagnostics(
        #[case] action: &str,
    ) -> testresult::TestResult {
        use crate::{
            context::{
                SequenceInfoRead,
                dependency::{DependencyIdentity, DependencyKind},
            },
            names::ColumnName,
        };

        let mut context = test_helpers::apply(
            test_helpers::serial_context(),
            "CREATE TABLE t(id integer GENERATED ALWAYS AS IDENTITY, a serial, b integer,
                g integer GENERATED ALWAYS AS (1) STORED);
             ALTER TABLE t ALTER b SET DEFAULT 42;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let name = FullName::with_schema("public", "t");
        let before = context.get_table_impl(&name).unwrap().clone();
        assert_eq!(before.alter_statements().len(), 1);
        let sequence = FullName::with_schema("public", "t_id_seq");
        let identity = context.get_sequence_impl(&sequence).unwrap().clone();
        let owner = DependencyIdentity::TableColumn(before.id(), ColumnName::from("id"));

        let default = DependencyIdentity::ColumnDefault(before.id(), ColumnName::from("a"));
        let dependencies = context.dependency_targets(&default).to_vec();
        assert_eq!(test_helpers::sequence_targets(&dependencies).len(), 1);

        let sql = format!("ALTER TABLE t ALTER a DROP DEFAULT, ALTER {action}");
        let statement = test_helpers::public_analysis_statement(&sql, Dialect::postgres());
        let StatementNode::AlterRelation(syntax) = statement.node() else {
            panic!("ALTER TABLE");
        };
        let ast = test_helpers::analyze_alter(&mut context, syntax)?;
        assert!(!context.discard_diagnostics().is_empty());

        assert!(matches!(
            context.apply_alter_table(ast.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Rejected)
        ));
        let after = context.get_table_impl(&name).unwrap();
        assert_eq!(after.id(), before.id());
        assert_eq!(after.alter_statements().len(), 1);
        for name in ["id", "a", "g", "b"] {
            let column = ColumnName::from(name);
            assert_eq!(
                after.get_column_def(&column),
                before.get_column_def(&column)
            );
        }
        let retained = context.get_sequence_impl(&sequence).unwrap();
        assert_eq!(retained.id(), identity.id());
        assert_eq!(retained.owning_table_id(), Some(before.id()));
        assert_eq!(retained.owning_column(), Some(&ColumnName::from("id")));
        assert!(context.registered_dependents(&owner).iter().any(|edge| {
            edge.dependent() == &DependencyIdentity::Sequence(identity.id())
                && edge.kind() == DependencyKind::Internal
        }));
        assert_eq!(context.dependency_targets(&default), dependencies);
        Ok(())
    }

    #[rstest::rstest]
    #[case::missing("missing_index", "index_not_found")]
    #[case::foreign("other_index", "index_invalid_alteration")]
    fn cluster_target_rejection_survives_suppressed_diagnostics(
        #[case] index: &str,
        #[case] diagnostic: &str,
        #[values(false, true)] suppress: bool,
    ) -> testresult::TestResult {
        let mut context = test_helpers::postgres(
            "CREATE TABLE t(a integer);
             CREATE TABLE other(a integer);
             CREATE INDEX own_index ON t(a);
             CREATE INDEX other_index ON other(a)",
        )?;
        let name = FullName::with_schema("public", "t");
        let sql = format!("ALTER TABLE t CLUSTER ON {index}");
        let statement = test_helpers::public_analysis_statement(&sql, Dialect::postgres());
        let (alteration, mut context) = if suppress {
            let StatementNode::AlterRelation(syntax) = statement.node() else {
                panic!("ALTER TABLE");
            };
            let ast = test_helpers::analyze_alter(&mut context, syntax)?;
            let problems = context.discard_diagnostics();
            assert_eq!(problems[0].code(), diagnostic);
            (ast, context)
        } else {
            let (ast, context) = AlterTable::analyze(&statement, context)?.into_parts();
            assert_eq!(context.problems()[0].code(), diagnostic);
            (ast, context)
        };
        assert!(matches!(
            context.apply_alter_table(alteration.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Rejected)
        ));
        assert_eq!(context.problems().len(), usize::from(!suppress));
        assert!(
            context
                .get_table_impl(&name)
                .unwrap()
                .alter_statements()
                .is_empty()
        );

        let context = test_helpers::apply(context, "ALTER TABLE t CLUSTER ON own_index")?;
        assert_eq!(
            context
                .get_table_impl(&name)
                .unwrap()
                .alter_statements()
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn index_collision_discards_staged_constraint_and_dependency_removals() -> testresult::TestResult
    {
        let parent = test_helpers::postgres(
            "CREATE TABLE t(a integer CONSTRAINT original PRIMARY KEY, b integer);
             CREATE TABLE child(a integer, CONSTRAINT child_fk FOREIGN KEY (a) REFERENCES t(a))",
        )?
        .freeze();
        let table_name = FullName::with_schema("public", "t");
        let child_name = FullName::with_schema("public", "child");
        let old_index = FullName::with_schema("public", "original");
        let statement = test_helpers::public_analysis_statement(
            "ALTER TABLE t DROP CONSTRAINT original CASCADE, ADD CONSTRAINT occupied UNIQUE(b)",
            Dialect::postgres(),
        );
        let (ast, context) = AlterTable::analyze(
            &statement,
            test_helpers::schema_creation_child(parent.clone()),
        )?
        .into_parts();
        let mut context = test_helpers::apply(context, "CREATE TABLE occupied(a integer)")?;
        assert!(matches!(
            context.apply_alter_table(ast.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Rejected)
        ));
        assert_eq!(context.problems()[0].code(), "conflicting_creation");
        for table in [
            context.get_table_impl(&table_name).unwrap(),
            parent.get_table_impl(&table_name).unwrap(),
        ] {
            assert!(table.alter_statements().is_empty());
            assert!(table.constraint("original").is_some());
            assert!(table.constraint("occupied").is_none());
        }
        assert!(context.get_index_impl(&old_index).is_some());
        assert!(parent.get_index_impl(&old_index).is_some());
        assert!(
            context
                .get_table_impl(&child_name)
                .unwrap()
                .constraint("child_fk")
                .is_some()
        );
        assert!(
            parent
                .get_table_impl(&child_name)
                .unwrap()
                .constraint("child_fk")
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn fatal_activation_failure_discards_earlier_staged_effects() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TABLE t(a integer);
             CREATE RULE first_rule AS ON INSERT TO t DO INSTEAD NOTHING;
             CREATE RULE second_rule AS ON INSERT TO t DO INSTEAD NOTHING",
        )?
        .freeze();
        let name = FullName::with_schema("public", "t");
        let first = RuleIdentity::new(&name, "first_rule");
        let second = RuleIdentity::new(&name, "second_rule");
        let statement = test_helpers::public_analysis_statement(
            "ALTER TABLE t DISABLE RULE first_rule, DISABLE RULE second_rule",
            Dialect::postgres(),
        );
        let (alteration, mut context) = AlterTable::analyze(
            &statement,
            test_helpers::schema_creation_child(parent.clone()),
        )?
        .into_parts();
        context.store_rule(&second, None);
        assert!(matches!(
            context.apply_alter_table(alteration.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Fatal(_))
        ));
        assert_eq!(
            context.rule(&first).unwrap().activation(),
            ActivationMode::Ordinary
        );
        assert!(context.rule(&second).is_none());
        assert_eq!(
            parent.rule(&second).unwrap().activation(),
            ActivationMode::Ordinary
        );
        assert!(
            context
                .get_table_impl(&name)
                .unwrap()
                .alter_statements()
                .is_empty()
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_not_null_constraint_application {
    use crate::{
        context::{ParseContext, SearchPathWrite, TableInfoRead},
        names::{FullName, SchemaName},
        sem::{Constraint, PgBuiltInType},
        test_helpers,
        test_helpers::TestParseContext,
    };

    #[test]
    fn rejected_not_null_name_leaves_the_table_unchanged() -> testresult::TestResult {
        let mut base = TestParseContext::default().with_postgres_version("18");
        base.set_search_path(&[SchemaName::from("public")]);
        base.setup_type(PgBuiltInType::int4());
        let context = test_helpers::apply(
            test_helpers::schema_creation_child(base.freeze()),
            "CREATE TABLE t (id integer PRIMARY KEY, other integer)",
        )?;
        let name = FullName::with_schema("public", "t");
        let context = test_helpers::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT other_name NOT NULL id NOT VALID, ADD CONSTRAINT sibling NOT NULL other NOT VALID",
        )?;
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        assert_eq!(
            context.problems()[0].code(),
            "alter_column_not_null_conflict"
        );
        let table = context.get_table_impl(&name).expect("original table");
        assert!(table.constraint("t_id_not_null").is_some());
        assert!(table.constraint("other_name").is_none());
        assert!(table.constraint("sibling").is_none());
        assert!(table.alter_statements().is_empty());
        Ok(())
    }

    #[test]
    fn non_key_reuse_preserves_the_original_declaration() -> testresult::TestResult {
        let mut base = TestParseContext::default().with_postgres_version("18");
        base.set_search_path(&[SchemaName::from("public")]);
        base.setup_type(PgBuiltInType::int4());
        let name = FullName::with_schema("public", "t");
        let context = test_helpers::apply(
            test_helpers::schema_creation_child(base.freeze()),
            "CREATE TABLE t (id integer, other integer)",
        )?;
        let context = test_helpers::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT original NOT NULL id NOT VALID",
        )?;
        let context = test_helpers::apply(context, "ALTER TABLE t ALTER COLUMN id SET NOT NULL")?;
        let context = test_helpers::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT original NOT NULL id NOT VALID",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let context = test_helpers::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT replacement NOT NULL id NOT VALID, ADD CONSTRAINT sibling NOT NULL other",
        )?;
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        assert_eq!(
            context.problems()[0].code(),
            "alter_column_not_null_conflict"
        );

        let table = context.get_table_impl(&name).expect("original table");
        let Some(Constraint::NotNull(value, true)) = table.constraint("original") else {
            panic!("expected the original NOT NULL constraint");
        };
        assert!(value.is_validated());
        assert!(!value.no_inherit());
        assert!(table.constraint("replacement").is_none());
        assert!(table.constraint("sibling").is_none());
        assert_eq!(table.alter_statements().len(), 3);

        let context = test_helpers::apply(context, "ALTER TABLE t ALTER COLUMN id DROP NOT NULL")?;
        let context = test_helpers::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT replacement NOT NULL id",
        )?;
        let table = context.get_table_impl(&name).expect("updated table");
        assert!(table.constraint("original").is_none());
        assert!(table.constraint("replacement").is_some());
        Ok(())
    }
}
