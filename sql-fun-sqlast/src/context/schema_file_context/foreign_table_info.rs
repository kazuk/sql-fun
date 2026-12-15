use crate::context::schema_file_context::{SchemaCatalog, SchemaFileContext};
use crate::sem::Kind;
use crate::sem::TypeReference;
use crate::{
    context::{
        ForeignTableInfoRead, ForeignTableInfoWrite, TypeInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::FullName,
    sem::{
        AnalysisError, CompositeFieldCollection, CompositeFieldDefinition, CreateCompositeType,
        ForeignTableDefinition, ForeignTableId, TypeDefinition,
    },
};
use std::sync::Arc;

impl ForeignTableInfoRead for SchemaCatalog {
    fn foreign_table(&self, name: &FullName) -> Option<&ForeignTableDefinition> {
        match self.foreign_tables.get(name) {
            Some(entry) => entry.as_ref(),
            None => self.base.foreign_table(name),
        }
    }
    fn foreign_table_by_id(&self, id: ForeignTableId) -> Option<&ForeignTableDefinition> {
        if let Some(local) = self
            .foreign_tables
            .values()
            .flatten()
            .find(|table| table.id() == id)
        {
            return Some(local);
        }
        let inherited = self.base.foreign_table_by_id(id)?;
        self.foreign_table(inherited.name())
            .filter(|table| table.id() == id)
    }
}

impl ForeignTableInfoWrite for SchemaFileContext {
    fn register_foreign_table(
        &mut self,
        table: &ForeignTableDefinition,
    ) -> Result<(), AnalysisError> {
        let Ok(server) = table.server() else {
            return AnalysisError::raise_unexpected_none("foreign table server binding");
        };
        let catalog = &mut self.inner.catalog;
        let targets =
            catalog.semantic_dependency_targets(|visitor| table.visit_references(visitor))?;
        let mut fields = CompositeFieldCollection::default();
        for (name, column) in table.columns().named_columns() {
            fields.push(CompositeFieldDefinition::new(
                name.as_str(),
                &column.get_type_cloned(),
                &None,
            ));
        }
        let row = CreateCompositeType::new(table.name(), &fields);
        catalog.renamed_relations.remove(table.name());
        catalog.view_tombstones.remove(table.name());
        catalog
            .objects
            .insert(&table.name().to_string(), Kind::ForeignTable);
        catalog.store_type_definition(table.name(), TypeDefinition::CompositeType(row));
        catalog.renamed_types.remove(table.name());
        for sequence in table.sequences() {
            catalog.store_sequence(sequence.name(), sequence);
        }
        catalog.ensure_generated_array(table.name());
        let row = DependencyIdentity::Type(TypeReference::concrete_type_ref(table.name(), false));
        let array = DependencyIdentity::Type(TypeReference::concrete_type_ref(table.name(), true));
        for (target, dependent) in [
            (DependencyIdentity::ForeignTable(table.id()), row.clone()),
            (row, array),
        ] {
            catalog.register_dependency(
                target,
                DependencyRegistration::new(
                    dependent,
                    DependencyKind::Internal,
                    Arc::new(table.id()),
                ),
            );
        }
        catalog
            .foreign_tables
            .insert(table.name().clone(), Some(table.clone()));
        for target in targets
            .into_vec()
            .into_iter()
            .chain(table.parents().iter().cloned())
            .chain(std::iter::once(DependencyIdentity::foreign_server(
                server.name(),
            )))
        {
            if target == DependencyIdentity::ForeignTable(table.id()) {
                continue;
            }
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    DependencyIdentity::ForeignTable(table.id()),
                    DependencyKind::Normal,
                    Arc::new(table.id()),
                ),
            );
        }
        Ok(())
    }
}

impl CatalogDependent for ForeignTableId {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }
    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let catalog = &mut context.inner.catalog;
        let Some(table) = catalog.foreign_table_by_id(*self) else {
            return Ok(());
        };
        let name = table.name().clone();
        if let Some(id) = catalog.type_id_impl(&name) {
            catalog.remove_named_type(id)?;
        }
        catalog.renamed_relations.insert(name.clone());
        catalog.foreign_tables.insert(name, None);
        context.clear_dependencies(&DependencyIdentity::ForeignTable(*self));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ForeignTableInfoRead, ParseContext, TypeInfoRead,
            dependency::DependencyIdentity,
        },
        names::FullName,
        test_helpers::{
            ownership::ownership_context, schema_creation::child, statements::schema_postgres,
        },
    };

    #[test]
    fn foreign_table_cascade_preserves_frozen_parent() -> testresult::TestResult {
        let parent = schema_postgres(
            "
CREATE EXTENSION wrappers;
CREATE FOREIGN DATA WRAPPER wrapper;
ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER wrapper;
CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
CREATE FOREIGN TABLE remote_data(i integer NOT NULL) SERVER srv;
",
            ownership_context(),
        )?
        .freeze();
        let name = FullName::with_schema("public", "remote_data");
        let id = parent.foreign_table(&name).unwrap().id();
        let target = DependencyIdentity::foreign_server("srv");
        let dependent = DependencyIdentity::ForeignTable(id);
        assert!(parent.dependency_targets(&dependent).contains(&target));
        assert!(
            parent
                .direct_dependents(&target)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        let removed = schema_postgres("DROP EXTENSION wrappers CASCADE", child(parent.clone()))?;
        assert!(removed.foreign_table_by_id(id).is_none());
        assert!(removed.foreign_table(&name).is_none());
        assert!(removed.get_type_impl(&name).is_none());
        assert!(removed.dependency_targets(&dependent).is_empty());
        assert!(parent.foreign_table_by_id(id).is_some());
        assert!(parent.get_type_impl(&name).is_some());
        let recreated = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper; CREATE SERVER srv FOREIGN DATA WRAPPER wrapper; CREATE FOREIGN TABLE remote_data(i text) SERVER srv;",
            removed,
        )?;
        assert_ne!(recreated.foreign_table(&name).unwrap().id(), id);
        assert!(recreated.foreign_table_by_id(id).is_none());
        Ok(())
    }
}
