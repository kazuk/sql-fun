//! Stage dependent metadata before committing one catalog identity transition.

use crate::context::dependency::DependencyIdentity;
use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        ForeignTableInfoRead, IndexInfoRead, ParseContext, TableInfoRead, TypeInfoRead,
        ViewInfoRead,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, TableName},
    sem::{
        AlterTable, AnalysisError, ColumnRename, CreateIndex, CreateRule, CreateTable,
        CreateTrigger, RuleIdentity, RuleReferences, TriggerIdentity, TriggerReferences,
        TypeDefinition, ViewLike,
    },
};

impl SchemaFileContext {
    pub(super) fn apply_table_rename(
        &mut self,
        alteration: &AlterTable,
        destination: &TableName,
    ) -> Result<(), AnalysisError> {
        let Some(original) = alteration.resolved_target(self) else {
            return AnalysisError::raise_unexpected_none("applicable rename target");
        };
        let Some(mut definition) = self.get_table_impl(original.full_name()).cloned() else {
            return AnalysisError::raise_unexpected_none("bound rename table");
        };
        definition.stage_alter(alteration)?;
        definition.rename_relation(&original, destination);
        definition.rename_expressions(&original, destination)?;
        self.inner
            .catalog
            .prepare_table_expressions(&mut definition)?;
        let updates = RenameUpdates::prepare(self, &original, destination)?;
        // All fallible work precedes the commit. A frozen parent is never changed.
        let key = self.inner.catalog.relation_identity(original.full_name());
        let new = self
            .inner
            .catalog
            .relation_identity(destination.full_name());
        if key != new && !self.inner.catalog.tables.rekey(&key, &new) {
            return AnalysisError::raise_unexpected_input("invalid table rename");
        }
        self.inner.catalog.renamed_relations.insert(key.clone());

        if self.dialect() == Dialect::postgres() {
            for kind in [ObjectKind::TABLE, ObjectKind::TYPE] {
                self.inner
                    .catalog
                    .rename_extension_member(kind, &key, destination.full_name());
            }
            let id = self.inner.catalog.type_id_impl(&key);
            self.inner.catalog.renamed_types.insert(key.clone());
            self.inner
                .catalog
                .vacate_generated_array_name(destination.full_name());
            self.inner.catalog.types.store_definition(
                destination.full_name(),
                TypeDefinition::table_ref(destination, definition.id()),
                id,
            );
            self.inner
                .catalog
                .rename_generated_array(destination.full_name());
        }
        self.inner
            .catalog
            .store_table(destination.full_name(), &definition);
        updates.commit(&mut self.inner.catalog);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct RenameUpdates {
    tables: Vec<(FullName, CreateTable)>,
    views: Vec<(FullName, ViewLike)>,
    triggers: Vec<(TriggerIdentity, CreateTrigger)>,
    rules: Vec<(RuleIdentity, CreateRule)>,
    indexes: Vec<CreateIndex>,
}

impl RenameUpdates {
    fn prepare(
        context: &SchemaFileContext,
        old: &TableName,
        new: &TableName,
    ) -> Result<Self, AnalysisError> {
        let mut updates = Self::prepare_type(context, old, new)?;
        updates.indexes = context
            .indexes_for_table(old)
            .into_iter()
            .cloned()
            .collect();
        for index in &mut updates.indexes {
            index.rename_relation(old, new)?;
        }
        Ok(updates)
    }

    pub(super) fn prepare_type(
        context: &SchemaFileContext,
        old: &TableName,
        new: &TableName,
    ) -> Result<Self, AnalysisError> {
        let mut updates = Self::default();
        updates.collect_relations(context, &RenameChange::relation(old, new))?;
        Ok(updates)
    }

    pub(super) fn prepare_column(
        context: &SchemaFileContext,
        rename: &ColumnRename,
    ) -> Result<Self, AnalysisError> {
        let mut updates = Self::default();
        updates.collect_relations(context, &RenameChange::column(rename))?;
        if let Some(table) = context.foreign_table(rename.table().full_name()) {
            updates.collect_triggers(
                context,
                table.name(),
                table.triggers(),
                &RenameChange::column(rename),
            )?;
        }
        updates.indexes = context
            .indexes_for_relation(rename.table().full_name())
            .into_iter()
            .cloned()
            .collect();
        for index in &mut updates.indexes {
            index.rename_column(rename)?;
        }
        Ok(updates)
    }
    fn collect_relations(
        &mut self,
        context: &SchemaFileContext,
        change: &RenameChange<'_>,
    ) -> Result<(), AnalysisError> {
        for name in DependencyIdentity::affected_relations(context, change.original().full_name()) {
            if let Some(table) = context.get_table_impl(&name) {
                self.collect_links(context, &name, table.triggers(), table.rules(), change)?;
                if &name != change.original().full_name() {
                    let mut table = table.clone();
                    change.table(&mut table)?;
                    context
                        .inner
                        .catalog
                        .prepare_table_expressions(&mut table)?;
                    self.tables.push((name.clone(), table));
                }
            }
            if let Some(view) = context.get_view_impl(&name) {
                if let (Some(triggers), Some(rules)) = (view.triggers(), view.rules()) {
                    self.collect_links(context, &name, triggers, rules, change)?;
                }
                let mut view = view.clone();
                change.view(context, &mut view)?;
                self.views.push((name, view));
            }
        }
        Ok(())
    }
    fn collect_links(
        &mut self,
        context: &SchemaFileContext,
        name: &FullName,
        triggers: &TriggerReferences,
        rules: &RuleReferences,
        change: &RenameChange<'_>,
    ) -> Result<(), AnalysisError> {
        self.collect_triggers(context, name, triggers, change)?;
        for rule in rules.resolve(context) {
            let identity = rule.identity().clone();
            let mut rule = rule.clone();
            change.rule(&mut rule)?;
            self.rules.push((identity, rule));
        }
        Ok(())
    }
    fn collect_triggers(
        &mut self,
        context: &SchemaFileContext,
        name: &FullName,
        triggers: &TriggerReferences,
        change: &RenameChange<'_>,
    ) -> Result<(), AnalysisError> {
        for trigger in triggers.resolve(context, name) {
            let identity = trigger.identity().clone();
            let mut trigger = trigger.clone();
            change.trigger(context, &mut trigger)?;
            self.triggers.push((identity, trigger));
        }
        Ok(())
    }

    pub(super) fn commit(self, catalog: &mut SchemaCatalog) {
        for (identity, trigger) in self.triggers {
            catalog.triggers.insert(identity, None);
            catalog
                .triggers
                .insert(trigger.identity().clone(), Some(trigger));
        }
        for (identity, rule) in self.rules {
            catalog.rules.insert(identity, None);
            catalog.rules.insert(rule.identity().clone(), Some(rule));
        }
        for (name, table) in self.tables {
            catalog.store_table(&name, &table);
        }
        for (name, view) in self.views {
            catalog.views.insert(&name, &view);
        }
        for index in self.indexes {
            catalog.store_index(&index);
        }
    }
}

// The catalog inventory and staging rules are shared by both identity edits.
enum RenameChange<'a> {
    Relation(&'a TableName, &'a TableName),
    Column(&'a ColumnRename),
}
impl<'a> RenameChange<'a> {
    const fn relation(old: &'a TableName, new: &'a TableName) -> Self {
        Self::Relation(old, new)
    }
    const fn column(rename: &'a ColumnRename) -> Self {
        Self::Column(rename)
    }
    const fn original(&self) -> &TableName {
        match self {
            Self::Relation(old, _) => old,
            Self::Column(rename) => rename.table(),
        }
    }
    fn table(&self, table: &mut CreateTable) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => {
                table.rename_relation(old, new);
                table.rename_expressions(old, new)
            }
            Self::Column(rename) => table.rename_column_dependencies(rename, false),
        }
    }
    fn view(&self, context: &SchemaFileContext, view: &mut ViewLike) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => view.rename_relation(old, new),
            Self::Column(rename) if rename.rewrites_outputs() => {
                rename.rewrite_sqlite_view(context, view)
            }
            Self::Column(rename) => view.rename_column(rename),
        }
    }
    fn trigger(
        &self,
        context: &SchemaFileContext,
        trigger: &mut CreateTrigger,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => trigger.rename_relation(old, new),
            Self::Column(rename) if rename.rewrites_outputs() => {
                rename.rewrite_sqlite_trigger(context, trigger)
            }
            Self::Column(rename) => trigger.rename_column(rename),
        }
    }
    fn rule(&self, rule: &mut CreateRule) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => rule.rename_relation(old, new),
            Self::Column(rename) => rule.rename_column(rename),
        }
    }
}
