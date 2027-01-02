//! Stage dependent metadata before committing one catalog identity transition.

use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::{Index, RelationDependencies, Rule, Table, Trigger, View},
    context::{
        ForeignTableInfoRead, IndexInfoRead, ParseContext, TableInfoRead, ViewInfoRead,
        dependency::DependencyIdentity,
        schema_file_context::{
            SchemaCatalog, SchemaFileContext,
            layered_map::{RuleUpdates, TriggerUpdates},
        },
    },
    names::{FullName, TableName},
    sem::{AlterTable, AnalysisError, ColumnRename},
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
        // Apply the prepared changes in the current catalog layer.
        let key = self.inner.catalog.relation_identity(original.full_name());
        let new = self
            .inner
            .catalog
            .relation_identity(destination.full_name());
        if key != new {
            self.inner.catalog.rekey_table(&key, &new)?;
        }
        self.inner.catalog.renamed_relations.insert(key.clone());

        if self.dialect() == Dialect::postgres() {
            for kind in [ObjectKind::TABLE, ObjectKind::TYPE] {
                self.inner
                    .catalog
                    .rename_extension_member(kind, &key, destination.full_name());
            }

            self.inner
                .catalog
                .vacate_generated_array_name(destination.full_name());
            self.inner
                .catalog
                .types
                .rekey(&key, destination.full_name())?;
            self.inner
                .catalog
                .rename_generated_array(destination.full_name());
        }
        self.inner
            .catalog
            .store_table(destination.full_name(), &definition);
        updates.commit(&mut self.inner.catalog);
        self.resolve_pending_sqlite_foreign_keys(destination.full_name(), definition.id())?;
        Ok(())
    }
}

#[cfg(test)]
#[cfg(feature = "sqlite")]
mod tests {
    use crate::{
        context::{
            ParseContext, TableInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::{ColumnName, FullName},
        sem::ColumnConstraintTrait,
        test_helpers,
    };

    #[test]
    fn rename_publishes_pending_foreign_keys_after_dependent_updates() -> testresult::TestResult {
        let statements = [
            "CREATE TABLE original(id PRIMARY KEY)",
            "CREATE TABLE child(x REFERENCES PaReNt(id), y REFERENCES original(id), z, FOREIGN KEY(z) REFERENCES parent(id))",
        ];
        let initial = test_helpers::sqlite_schema(&statements)?;
        let original = FullName::with_schema("main", "original");
        let parent = FullName::with_schema("main", "parent");
        let child = FullName::with_schema("main", "child");
        let id = initial.get_table_impl(&original).unwrap().id();
        let frozen = initial.freeze();
        for path in ["first.sql", "sibling.sql"] {
            let layer = test_helpers::statements_layer(&frozen, std::path::Path::new(path));
            let result =
                test_helpers::checks_apply(layer, "ALTER TABLE original RENAME TO parent")?;
            assert!(result.context().problems().is_empty());
            let layer = result.into_context();
            assert_eq!(layer.get_table_impl(&parent).unwrap().id(), id);
            let table = layer.get_table_impl(&child).unwrap();
            assert!(
                table
                    .catalog_inline_foreign_keys()
                    .all(|fk| fk.primary_key_table_id() == Some(id))
            );
            assert_eq!(
                table.foreign_keys().next().unwrap().target_table_id(),
                Some(id)
            );
            assert_eq!(
                layer
                    .registered_dependents(&DependencyIdentity::Table(id))
                    .len(),
                3
            );
            assert!(
                layer
                    .inner
                    .catalog
                    .tables
                    .pending_sqlite_foreign_keys(&parent)
                    .unwrap()
                    .is_empty()
            );
            let result =
                test_helpers::checks_apply(layer, "ALTER TABLE parent RENAME COLUMN id TO new_id")?;
            assert!(result.context().problems().is_empty());
            let table = result.context().get_table_impl(&child).unwrap();
            let columns: Vec<_> = table
                .catalog_inline_foreign_keys()
                .map(|fk| {
                    assert_eq!(fk.primary_key_column(), Some(&ColumnName::from("new_id")));
                    fk.column_name().as_str()
                })
                .collect();
            assert_eq!(columns, ["x", "y"]);
            let fk = table.foreign_keys().next().unwrap();
            assert_eq!(fk.source_columns(), &[ColumnName::from("z")]);
            assert_eq!(
                fk.target_columns(),
                Some([ColumnName::from("new_id")].as_slice())
            );
            assert!(frozen.get_table_impl(&parent).is_none());
            assert!(
                frozen
                    .get_table_impl(&child)
                    .unwrap()
                    .foreign_keys()
                    .next()
                    .unwrap()
                    .target_table_id()
                    .is_none()
            );
        }

        let oracle = ::rusqlite::Connection::open_in_memory()?;
        for sql in statements.into_iter().chain([
            "ALTER TABLE original RENAME TO parent",
            "ALTER TABLE parent RENAME COLUMN id TO new_id",
        ]) {
            oracle.execute_batch(sql)?;
        }
        let references: Vec<(String, String, String)> = oracle
            .prepare(r#"SELECT "table", "from", "to" FROM pragma_foreign_key_list('child') ORDER BY "from""#)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        assert_eq!(
            references,
            [
                ("PaReNt".into(), "x".into(), "new_id".into()),
                ("parent".into(), "y".into(), "new_id".into()),
                ("parent".into(), "z".into(), "new_id".into())
            ]
        );
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct RenameUpdates {
    tables: Vec<(FullName, Table)>,
    views: Vec<(FullName, View)>,
    triggers: TriggerUpdates,
    rules: RuleUpdates,
    indexes: Vec<Index>,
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
            updates.collect_triggers(context, table, &RenameChange::column(rename))?;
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
                self.collect_links(context, table, change)?;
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
                self.collect_links(context, view, change)?;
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
        owner: &impl RelationDependencies,
        change: &RenameChange<'_>,
    ) -> Result<(), AnalysisError> {
        self.collect_triggers(context, owner, change)?;
        for rule in owner.owned_rules(context)? {
            let identity = rule.identity().clone();
            let mut rule = rule.clone();
            change.rule(&mut rule)?;
            self.rules
                .prepare(&context.inner.catalog.rules, &identity, rule)?;
        }
        Ok(())
    }
    fn collect_triggers(
        &mut self,
        context: &SchemaFileContext,
        owner: &impl RelationDependencies,
        change: &RenameChange<'_>,
    ) -> Result<(), AnalysisError> {
        for trigger in owner.owned_triggers(context)? {
            let identity = trigger.identity().clone();
            let mut trigger = trigger.clone();
            change.trigger(context, &mut trigger)?;
            self.triggers
                .prepare(&context.inner.catalog.triggers, &identity, trigger)?;
        }
        Ok(())
    }

    pub(super) fn commit(self, catalog: &mut SchemaCatalog) {
        self.triggers.commit(&mut catalog.triggers);
        self.rules.commit(&mut catalog.rules);
        for (name, table) in self.tables {
            catalog.store_table(&name, &table);
        }
        for (name, view) in self.views {
            catalog.insert_view(&name, &view);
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
    fn table(&self, table: &mut Table) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => {
                table.rename_relation(old, new);
                table.rename_expressions(old, new)
            }
            Self::Column(rename) => table.rename_column_dependencies(rename, false),
        }
    }
    fn view(&self, context: &SchemaFileContext, view: &mut View) -> Result<(), AnalysisError> {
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
        trigger: &mut Trigger,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => trigger.rename_relation(old, new),
            Self::Column(rename) if rename.rewrites_outputs() => {
                rename.rewrite_sqlite_trigger(context, trigger)
            }
            Self::Column(rename) => trigger.rename_column(rename),
        }
    }
    fn rule(&self, rule: &mut Rule) -> Result<(), AnalysisError> {
        match self {
            Self::Relation(old, new) => rule.rename_relation(old, new),
            Self::Column(rename) => rule.rename_column(rename),
        }
    }
}
