//! Stage dependent metadata before committing one catalog identity transition.

use crate::context::schema_file_context::view_info::ViewDependencies;

use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        FunctionInfoRead, IndexInfoRead, ObjectInfoRead, OwnershipInfoRead, ParseContext,
        SequenceInfoRead, TableInfoRead, TypeInfoRead, ViewInfoRead,
        dependency::DependencyIdentity,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, TableName},
    sem::{
        AlterTable, AnalysisError, ColumnRename, CreateFunction, CreateIndex, CreateRule,
        CreateSequence, CreateTable, CreateTrigger, OverloadVariant, RuleIdentity, RuleReferences,
        TriggerIdentity, TriggerReferences, TypeDefinition, ViewLike,
    },
};

impl SchemaFileContext {
    pub(super) fn apply_table_rename(
        &mut self,
        alteration: &AlterTable,
        destination: &TableName,
    ) -> Result<(), AnalysisError> {
        let Some(original) = alteration.resolved_target() else {
            return AnalysisError::raise_unexpected_none("applicable rename target");
        };
        let Some(mut definition) = self.get_table_impl(original.full_name()).cloned() else {
            return AnalysisError::raise_unexpected_none("bound rename table");
        };
        let previous = definition.clone();
        definition.stage_alter(alteration)?;
        definition.rename_relation(original, destination);
        definition.rename_expressions(original, destination)?;
        let updates = RenameUpdates::prepare(self, original, destination)?;
        // All fallible work precedes the commit. A frozen parent is never changed.
        let key = self.inner.catalog.relation_identity(original.full_name());
        self.inner.catalog.renamed_relations.insert(key.clone());
        self.inner.catalog.renamed_tables.insert(key.clone());
        if self.dialect() == Dialect::postgres() {
            for kind in [ObjectKind::TABLE, ObjectKind::TYPE] {
                self.inner
                    .catalog
                    .rename_extension_member(kind, &key, destination.full_name());
            }
            self.inner.catalog.renamed_types.insert(key.clone());
            self.inner.catalog.types.insert_table_ref(destination);
            self.inner.catalog.rename_table_type_dependencies(
                &key,
                destination.full_name(),
                definition.declared_columns(),
            );
        }
        self.inner
            .catalog
            .store_table(destination.full_name(), &definition);
        for index in &updates.indexes {
            if let Some((_, constraint)) = index.owning_constraint() {
                self.unregister_dependency(
                    &DependencyIdentity::Constraint(
                        original.full_name().clone(),
                        constraint.to_owned(),
                    ),
                    &DependencyIdentity::Index(index.name().clone()),
                );
                self.register_index_owner(index);
            }
        }
        self.rename_foreign_key_owners(&key, destination.full_name(), &definition);
        self.inner.catalog.clear_sequence_defaults(&key, &previous);
        self.inner
            .catalog
            .register_table_sequence_defaults(destination.full_name(), &definition);
        updates.commit(&mut self.inner.catalog, destination);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct RenameUpdates {
    tables: Vec<(FullName, CreateTable)>,
    views: Vec<(FullName, ViewLike, ViewDependencies)>,
    triggers: Vec<(TriggerIdentity, CreateTrigger)>,
    rules: Vec<(RuleIdentity, CreateRule)>,
    types: Vec<(FullName, TypeDefinition)>,
    routines: Vec<(FullName, Vec<CreateFunction>)>,
    routine_dependency_moves: Vec<(DependencyIdentity, DependencyIdentity)>,
    routine_properties: Vec<((FullName, OverloadVariant), bool)>,
    indexes: Vec<CreateIndex>,
    sequences: Vec<CreateSequence>,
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
        updates.sequences = context.sequences_owned_by(old);
        Ok(updates)
    }

    pub(super) fn prepare_type(
        context: &SchemaFileContext,
        old: &TableName,
        new: &TableName,
    ) -> Result<Self, AnalysisError> {
        let mut updates = Self::default();
        updates.collect_relations(context, &RenameChange::relation(old, new))?;
        updates.collect_types(context, old, new);
        updates.collect_routines(context, old, new);
        Ok(updates)
    }

    pub(super) fn prepare_column(
        context: &SchemaFileContext,
        rename: &ColumnRename,
    ) -> Result<Self, AnalysisError> {
        let mut updates = Self::default();
        updates.collect_relations(context, &RenameChange::column(rename))?;
        updates.indexes = context
            .indexes_for_table(rename.table())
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
        for name in context.relation_names() {
            if let Some(table) = context.get_table_impl(&name) {
                self.collect_links(context, &name, table.triggers(), table.rules(), change)?;
                if &name != change.original().full_name() {
                    let mut table = table.clone();
                    change.table(&mut table)?;
                    self.tables.push((name.clone(), table));
                }
            }
            if let Some(view) = context.get_view_impl(&name) {
                if let (Some(triggers), Some(rules)) = (view.triggers(), view.rules()) {
                    self.collect_links(context, &name, triggers, rules, change)?;
                }
                let mut view = view.clone();
                change.view(context, &mut view)?;
                let dependencies = if context.dialect() == Dialect::postgres() {
                    ViewDependencies::collect(&view, context)?
                } else {
                    ViewDependencies::default()
                };
                self.views.push((name, view, dependencies));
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
        for trigger in triggers.resolve(context, name) {
            let identity = trigger.identity().clone();
            let mut trigger = trigger.clone();
            change.trigger(context, &mut trigger)?;
            self.triggers.push((identity, trigger));
        }
        for rule in rules.resolve(context) {
            let identity = rule.identity().clone();
            let mut rule = rule.clone();
            change.rule(&mut rule)?;
            self.rules.push((identity, rule));
        }
        Ok(())
    }

    fn collect_types(&mut self, context: &SchemaFileContext, old: &TableName, new: &TableName) {
        for reference in context.type_references() {
            if reference.is_array() == Some(false)
                && let Some(name) = reference.full_name()
                && name != old.full_name()
                && let Some(mut definition) = context.get_type_impl(name).cloned()
            {
                let before = definition.clone();
                definition.rename_relation(old, new);
                if definition != before {
                    self.types.push((name.clone(), definition));
                }
            }
        }
    }

    fn collect_routines(&mut self, context: &SchemaFileContext, old: &TableName, new: &TableName) {
        for name in context.declared_routine_names() {
            let mut definitions = context.routine_definitions(&name);
            let mut changed = false;
            let mut properties = Vec::new();
            for definition in &mut definitions {
                properties.extend(
                    definition
                        .overloads()
                        .renamed_row_properties(context, &name, old, new),
                );
                let before = definition.ownership_identity(&name);
                changed |= definition.rename_relation(old, new);
                let after = definition.ownership_identity(&name);
                if before != after {
                    self.routine_dependency_moves.push((
                        DependencyIdentity::Routine(before.into()),
                        DependencyIdentity::Routine(after.into()),
                    ));
                }
            }
            if changed {
                self.routine_properties.extend(properties);
                self.routines.push((name, definitions));
            }
        }
    }

    pub(super) fn commit(self, catalog: &mut SchemaCatalog, new: &TableName) {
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
        for (old, new) in self.routine_dependency_moves {
            catalog.move_outgoing_type_dependencies(&old, &new);
        }
        for (name, definitions) in self.routines {
            catalog
                .function_view_rows
                .retain(|(function, _), _| function != &name);
            catalog.replaced_routines.insert(name.clone());
            catalog.functions.replace(&name, &definitions);
        }
        catalog.function_view_rows.extend(self.routine_properties);
        for (name, definition) in self.types {
            catalog.types.replace_definition(&name, &definition);
        }
        for (name, table) in self.tables {
            catalog.store_table(&name, &table);
        }
        for (name, view, dependencies) in self.views {
            catalog.views.register(&name, &view, dependencies);
        }
        for index in self.indexes {
            catalog.store_index(&index);
        }
        for mut sequence in self.sequences {
            sequence.rename_owning_table(new);
            catalog.store_sequence(sequence.name(), &sequence);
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
