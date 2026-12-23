//! Move catalog bindings without changing the SQL that defined the objects.
use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, ForeignTableInfoRead, IndexInfoRead, ObjectInfoRead, OwnershipInfoRead,
        SequenceInfoRead, TableInfoRead, TypeInfoRead, ViewInfoRead,
        dependency::DependencyIdentity,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, SchemaName},
    sem::{AnalysisError, Kind, RenameSchema},
};

impl SchemaFileContext {
    pub(super) fn rename_schema(mut self, statement: &RenameSchema) -> Result<Self, AnalysisError> {
        if !statement.is_applicable() {
            return Ok(self);
        }
        let old = statement.original();
        let new = statement.destination();
        let catalog = &self.inner.catalog;
        let Some(schema) = catalog.schema_definition(old).cloned() else {
            return AnalysisError::raise_unexpected_none("bound schema rename");
        };
        let original = FullName::from_local_name(old);
        let destination = FullName::from_local_name(new);
        let old_key = original
            .to_sql(Dialect::postgres())
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        let new_key = destination
            .to_sql(Dialect::postgres())
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        let comment = catalog.schema_comment(old).map(str::to_owned);
        let source = DependencyIdentity::Schema(old.to_owned());
        let target = DependencyIdentity::Schema(new.to_owned());
        let namespace = SchemaName::from(new);
        let names = catalog.schema_member_names(&source);
        let catalog = &mut self.inner.catalog;
        for name in names {
            if name.schema().is_some_and(|schema| schema.as_str() == old) {
                catalog.move_schema_entry(&name, &name.replace_schema(&namespace));
            }
        }
        catalog.rekey_dependency_target(&source, &target);
        catalog.rename_extension_member(ObjectKind::SCHEMA, &original, &destination);
        catalog.schemas.insert(old, None);
        catalog.schemas.insert(new, Some(schema));
        catalog.schema_comments.insert(&old_key, None);
        catalog.schema_comments.insert(&new_key, comment);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            IndexInfoRead, OwnershipInfoRead, ParseContext, SequenceInfoRead, TableInfoRead,
            TypeInfoRead, ViewInfoRead,
        },
        names::FullName,
        test_helpers::schema_creation::{apply, child, postgres},
    };

    #[test]
    fn schema_rename_preserves_inherited_bindings() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA src;
             COMMENT ON SCHEMA src IS 'original';
             CREATE TABLE src.t(i integer);
             CREATE INDEX idx ON src.t(i);
             CREATE SEQUENCE src.seq;
             CREATE VIEW src.v AS SELECT i FROM src.t;",
        )?
        .freeze();
        let old = FullName::with_schema("src", "t");
        let new = FullName::with_schema("dst", "t");
        let table = parent.get_table_impl(&old).unwrap().id();
        let sequence = parent
            .get_sequence_impl(&FullName::with_schema("src", "seq"))
            .unwrap()
            .id();
        let index = parent
            .get_index_impl(&FullName::with_schema("src", "idx"))
            .unwrap()
            .id();
        let view = parent
            .get_view_impl(&FullName::with_schema("src", "v"))
            .unwrap()
            .id();
        let context = apply(
            child(parent.clone()),
            "ALTER SCHEMA src RENAME TO dst; CREATE SCHEMA src;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.get_table_impl(&old).is_none());
        assert_eq!(context.get_table_by_id(table).unwrap().0, &new);
        assert_eq!(
            context.get_view_by_id(view).unwrap().0,
            &FullName::with_schema("dst", "v")
        );
        assert_eq!(
            context.get_sequence_by_id(sequence).unwrap().0,
            &FullName::with_schema("dst", "seq")
        );
        assert_eq!(
            context
                .get_index_impl(&FullName::with_schema("dst", "idx"))
                .unwrap()
                .id(),
            index
        );
        assert_eq!(context.type_id_impl(&new), parent.type_id_impl(&old));
        assert_eq!(context.schema_comment("dst"), Some("original"));
        assert_eq!(context.schema_comment("src"), None);
        assert!(parent.schema_definition("dst").is_none());
        let rejected = apply(context, "ALTER SCHEMA dst RENAME TO src")?;
        assert_eq!(rejected.get_table_by_id(table).unwrap().0, &new);
        assert_eq!(rejected.problems().len(), 1);
        let removed = apply(rejected, "DROP SCHEMA dst CASCADE")?;
        assert!(removed.get_table_by_id(table).is_none());
        assert!(removed.get_view_by_id(view).is_none());
        Ok(())
    }
}

impl SchemaCatalog {
    fn schema_member_names(&self, source: &DependencyIdentity) -> Vec<FullName> {
        self.registered_dependents(source)
            .iter()
            .filter_map(|edge| match edge.dependent() {
                DependencyIdentity::Table(id) => Some(self.get_table_by_id(*id)?.0),
                DependencyIdentity::View(id) => Some(self.get_view_by_id(*id)?.0),
                DependencyIdentity::Sequence(id) => Some(self.get_sequence_by_id(*id)?.0),
                DependencyIdentity::ForeignTable(id) => Some(self.foreign_table_by_id(*id)?.name()),
                DependencyIdentity::Type(reference) => reference.name_in_catalog(self),
                _ => None,
            })
            .cloned()
            .collect()
    }

    fn move_schema_entry(&mut self, old: &FullName, new: &FullName) {
        if let Some(id) = self.type_id_impl(old)
            && let Some(definition) = self.type_definition_impl(id).cloned()
        {
            self.renamed_types.insert(old.clone());
            self.renamed_types.remove(new);
            self.types.store_definition(new, definition, Some(id));
            self.rename_generated_array(new);
            self.rename_extension_member(ObjectKind::TYPE, old, new);
        }
        let Some(kind) = self.object_kind(old) else {
            return;
        };
        self.move_schema_indexes(old, new);
        let object = if let Some(table) = self.get_table_impl(old).cloned() {
            self.renamed_tables.insert(old.clone());
            self.renamed_tables.remove(new);
            self.tables.insert_create_table(new, table);
            ObjectKind::TABLE
        } else if let Some(view) = self.get_view_impl(old).cloned() {
            self.views.insert(new, &view);
            self.view_tombstones.remove(new);
            if view.is_materialized() {
                ObjectKind::MATERIALIZED_VIEW
            } else {
                ObjectKind::VIEW
            }
        } else if let Some(sequence) = self.get_sequence_impl(old).cloned() {
            self.sequences.insert(new, &sequence);
            ObjectKind::SEQUENCE
        } else if let Some(table) = self.foreign_table(old).cloned() {
            self.foreign_tables.insert(old.clone(), None);
            self.foreign_tables.insert(new.clone(), Some(table));
            ObjectKind::FOREIGN_TABLE
        } else {
            return;
        };
        self.rename_extension_member(object, old, new);
        self.renamed_relations.insert(old.clone());
        self.renamed_relations.remove(new);
        self.objects.insert(&new.to_string(), kind);
    }

    fn move_schema_indexes(&mut self, old: &FullName, new: &FullName) {
        let (Some(source), Some(destination)) = (old.schema(), new.schema()) else {
            return;
        };
        let indexes = self
            .indexes_for_relation(old)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        for index in indexes {
            let original = index.name().replace_schema(source);
            let name = original.replace_schema(destination);
            let dropped = std::sync::Arc::make_mut(&mut self.dropped_indexes);
            dropped.insert(original);
            dropped.remove(&name);
            self.renamed_relations.remove(&name);
            self.view_tombstones.remove(&name);
            self.objects.insert(&name.to_string(), Kind::index());
            self.index_names.insert(index.id(), name.clone());
            self.indexes.insert(&name.to_string(), index);
        }
    }
}
