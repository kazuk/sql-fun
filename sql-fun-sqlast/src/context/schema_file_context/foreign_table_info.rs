use crate::{
    ast::ObjectKind,
    catalog_objects::{ForeignTable, Sequence, Type},
    context::{
        ExtensionInfoRead, ForeignTableBinding, ForeignTableInfoRead, ForeignTableInfoWrite,
        FrozenBaseContext, GetSourcePathWithSpanOpt, TypeInfoRead, TypeInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{
            SchemaCatalog, SchemaFileContext,
            layered_map::{Definition, IdentifiedDefinition},
            table_rename::RenameUpdates,
        },
    },
    names::{ColumnName, FullName},
    sem::{
        ActivationChange, ActivationOutcome, AnalysisError, ColumnRename, CompositeFieldCollection,
        CompositeFieldDefinition, CreateCompositeType, ExtensionMembershipChange, ForeignActions,
        ForeignTableDefinition, ForeignTableId, Kind, OwnershipIdentity, RemovalCause,
        SourcePathWithSpan, TypeReference,
    },
};
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::context) struct ForeignTableDeletion {
    cause: RemovalCause,
    // Some causes carry only the statement kind.
    source: Option<SourcePathWithSpan>,
}

impl From<DependencyRemovalSource<'_>> for ForeignTableDeletion {
    fn from(source: DependencyRemovalSource<'_>) -> Self {
        Self {
            cause: source.removal_cause(),
            source: source.source_span().cloned(),
        }
    }
}

impl std::fmt::Debug for ForeignTableDeletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForeignTableDeletion")
            .field("cause", &self.cause)
            .field("source", &self.source)
            .finish()
    }
}

impl Definition<FullName> for ForeignTable {
    type Deletion = ForeignTableDeletion;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.foreign_table(key)
    }
}

impl IdentifiedDefinition<FullName> for ForeignTable {
    type Id = ForeignTableId;
    fn identity(&self) -> ForeignTableId {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: ForeignTableId) -> Option<&FullName> {
        Some(base.foreign_table_binding(id)?.name())
    }
}

impl ForeignTableInfoRead for SchemaCatalog {
    fn foreign_table(&self, name: &FullName) -> Option<&ForeignTable> {
        self.foreign_tables.get(name)
    }

    fn foreign_table_binding(&self, id: ForeignTableId) -> Option<ForeignTableBinding<'_>> {
        let (name, table) = self.foreign_tables.by_id(id)?;
        Some(ForeignTableBinding::new(name, table))
    }
}

impl SchemaFileContext {
    pub(crate) fn rename_foreign_column(
        &mut self,
        id: ForeignTableId,
        rename: &ColumnRename,
    ) -> Result<(), AnalysisError> {
        RenameUpdates::prepare_column(self, rename)?.commit(&mut self.inner.catalog);
        self.inner.catalog.rekey_dependency_target(
            &DependencyIdentity::foreign_column(id, rename.requested()),
            &DependencyIdentity::foreign_column(id, rename.destination()),
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_rename_updates_view_source_but_keeps_output {
    use crate::{
        context::ViewInfoRead,
        names::{ColumnName, FullName},
        test_helpers::foreign_schema,
    };
    #[test]
    fn rename_updates_view_source_but_keeps_output() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE FOREIGN TABLE f(i integer) SERVER srv;
             CREATE VIEW v AS SELECT i FROM f; ALTER FOREIGN TABLE f RENAME COLUMN i TO n;",
        )?;
        let view = FullName::with_schema("public", "v");
        let retained = context.get_view_impl(&view).unwrap();
        assert_eq!(
            retained
                .ordinary_definition()
                .unwrap()
                .query()
                .result_columns()
                .get_column_at(0)
                .unwrap()
                .expression()
                .unwrap()
                .view_source_column(),
            Some(&ColumnName::from("n"))
        );
        assert_eq!(retained.result_columns().names(), [ColumnName::from("i")]);
        assert_eq!(
            retained
                .ordinary_definition()
                .unwrap()
                .column_lineage()
                .source_column(0),
            Some(&ColumnName::from("n"))
        );

        Ok(())
    }
}

impl SchemaFileContext {
    pub(crate) fn move_foreign_type(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<(), AnalysisError> {
        TypeInfoWrite::rename_type(self, old, new)?;
        self.inner
            .catalog
            .rename_extension_member(ObjectKind::FOREIGN_TABLE, old, new);
        Ok(())
    }
    pub(crate) fn remove_foreign_dependencies(
        &mut self,
        id: ForeignTableId,
        names: &[ColumnName],
        removals: &[DependencyRegistration],
    ) -> Result<(), AnalysisError> {
        let source = self.get_source_path_with_span().cloned();
        self.apply_dependency_removals(
            removals,
            DependencyRemovalSource::alter_foreign_table(source.as_ref()),
        )?;
        for name in names {
            self.clear_dependencies(&DependencyIdentity::foreign_column(id, name));
        }
        Ok(())
    }
    pub(crate) fn activate_foreign_triggers(
        &mut self,
        change: &ActivationChange,
    ) -> Result<(), AnalysisError> {
        if let ActivationOutcome::Resolved(ids) = change.outcome() {
            for id in ids {
                self.update_activation(id, change.mode())?;
            }
        }
        Ok(())
    }
}

impl SchemaFileContext {
    pub(crate) fn publish_foreign_table(
        &mut self,
        id: ForeignTableId,
        actions: &ForeignActions,
    ) -> Result<(), AnalysisError> {
        let Some(binding) = self.foreign_table_binding(id) else {
            return AnalysisError::raise_unexpected_none("bound foreign table");
        };
        let name = binding.name().clone();
        let mut table = binding.definition().clone();
        if table.name() != &name {
            table.rebind_name(name);
        }
        table.apply_actions(actions, self)?;
        for action in actions.iter() {
            if let Some(rename) = action.column_rename() {
                self.rename_foreign_column(id, rename)?;
            }
            if let Some((old, new)) = action.relocation() {
                self.move_foreign_type(old, new)?;
            }
        }
        self.install_foreign_table(table)?;
        for action in actions.iter() {
            if let Some((names, removals)) = action.dropped_columns() {
                self.remove_foreign_dependencies(id, names, removals)?;
            }
            if let Some(change) = action.activation() {
                self.activate_foreign_triggers(change)?;
            }
        }
        self.publish_descendants(actions.descendants(), None)?;
        Ok(())
    }
}

impl SchemaFileContext {
    fn install_foreign_table(&mut self, table: ForeignTable) -> Result<(), AnalysisError> {
        let Ok(server) = table.server() else {
            return AnalysisError::raise_unexpected_none("foreign table server binding");
        };
        let catalog = &mut self.inner.catalog;
        let targets =
            catalog.semantic_dependency_targets(|visitor| table.visit_references(visitor))?;
        let previous = if let Some(binding) = catalog.foreign_table_binding(table.id()) {
            let parents = binding.definition().parents().to_vec();
            if binding.name() != table.name() {
                let old = binding.name().clone();
                catalog.foreign_tables.rekey(&old, table.name())?;
            }
            Some(parents)
        } else {
            None
        };
        if previous.is_some() {
            catalog.clear_dependency_sources_matching(
                &DependencyIdentity::foreign_table(table.id()),
                |kind| matches!(kind, DependencyKind::Normal),
            );
        }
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
        catalog
            .objects
            .insert(&table.name().to_string(), Kind::ForeignTable);
        let row = Type::relation_row(row, catalog.type_id_impl(table.name()));
        catalog.store_type_definition(table.name(), row);
        if previous.is_none() {
            for sequence in table.sequences() {
                let installed_sequence = Sequence::from_create_sequence(sequence, self);
                self.inner
                    .catalog
                    .store_sequence(sequence.name(), &installed_sequence);
            }
        }
        let catalog = &mut self.inner.catalog;
        catalog.ensure_generated_array(table.name());
        let row = DependencyIdentity::Type(TypeReference::concrete_type_ref(table.name(), false));
        let array = DependencyIdentity::Type(TypeReference::concrete_type_ref(table.name(), true));
        for (target, dependent) in [
            (DependencyIdentity::foreign_table(table.id()), row.clone()),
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
        let name = table.name().clone();
        let id = table.id();
        let parents = table.parents().to_vec();
        catalog.foreign_tables.insert(&name, table);
        catalog.sync_inheritance(
            &DependencyIdentity::foreign_table(id),
            previous.as_deref().unwrap_or_default(),
            &parents,
        );
        let action = DependencyRegistration::new(
            DependencyIdentity::foreign_table(id),
            DependencyKind::Normal,
            Arc::new(id),
        );
        catalog.register_namespace(&name, action.clone());
        for target in targets
            .into_vec()
            .into_iter()
            .chain(parents)
            .chain(std::iter::once(DependencyIdentity::foreign_server(server)))
        {
            if target == DependencyIdentity::foreign_table(id)
                || matches!(&target,DependencyIdentity::ForeignColumn(target_id,_) if *target_id==id)
            {
                continue;
            }
            self.register_dependency(target, action.clone());
        }
        if previous.is_none() {
            self.record_named_extension_member(ObjectKind::FOREIGN_TABLE, &name);
        }
        Ok(())
    }
}

impl ForeignTableInfoWrite for SchemaFileContext {
    fn apply_foreign_table(
        &mut self,
        id: ForeignTableId,
        actions: &ForeignActions,
    ) -> Result<(), AnalysisError> {
        self.publish_foreign_table(id, actions)
    }
    fn register_foreign_table(
        &mut self,
        table: &ForeignTableDefinition,
    ) -> Result<(), AnalysisError> {
        let installed = ForeignTable::from_foreign_table_definition(table, self);
        self.install_foreign_table(installed)
    }
}

#[cfg(test)]
mod relocation_tests {
    use crate::{
        context::{ForeignServerInfoRead, ForeignTableInfoRead, ParseContext},
        names::FullName,
        test_helpers::{
            apply_ownership_sql, foreign_schema, schema_creation_child as child, schema_postgres,
        },
    };

    #[test]
    fn local_schema_move_preserves_identity() -> testresult::TestResult {
        let context =
            foreign_schema("CREATE SCHEMA dst; CREATE FOREIGN TABLE f(i integer) SERVER srv;")?;
        let old = FullName::with_schema("public", "f");
        let id = context.foreign_table(&old).unwrap().id();
        let context = schema_postgres("ALTER FOREIGN TABLE f SET SCHEMA dst", context)?;
        let new = FullName::with_schema("dst", "f");
        assert!(context.foreign_table(&old).is_none());
        assert_eq!(context.foreign_table(&new).unwrap().id(), id);
        assert_eq!(context.foreign_table_binding(id).unwrap().name(), &new);
        Ok(())
    }

    #[test]
    fn inherited_relocations_keep_the_effective_binding() -> testresult::TestResult {
        let parent = foreign_schema(
            "CREATE SCHEMA dst;
             CREATE FOREIGN TABLE f(i integer) SERVER srv OPTIONS (remote 'r');
             CREATE FOREIGN TABLE g(i integer) SERVER srv;",
        )?
        .freeze();
        let f = FullName::with_schema("public", "f");
        let g = FullName::with_schema("public", "g");
        let id = parent.foreign_table(&f).unwrap().id();
        let other = parent.foreign_table(&g).unwrap().id();
        let rejected =
            apply_ownership_sql(child(parent.clone()), "ALTER FOREIGN TABLE f RENAME TO g")?
                .into_context();
        assert_eq!(rejected.problems().len(), 1);
        for (key, expected) in [(&f, id), (&g, other)] {
            assert_eq!(rejected.foreign_table(key).unwrap().id(), expected);
            assert_eq!(
                rejected.foreign_table_binding(expected).unwrap().name(),
                key
            );
        }
        let mut context = child(parent.clone());
        let mut old = f.clone();
        for (sql, new) in [
            (
                "ALTER FOREIGN TABLE f RENAME TO h",
                FullName::with_schema("public", "h"),
            ),
            (
                "ALTER FOREIGN TABLE h SET SCHEMA dst",
                FullName::with_schema("dst", "h"),
            ),
            (
                "ALTER SCHEMA dst RENAME TO moved",
                FullName::with_schema("moved", "h"),
            ),
        ] {
            context = schema_postgres(sql, context)?;
            assert!(context.foreign_table(&old).is_none());
            assert!(context.catalog().foreign_tables.deleted(&old).is_none());
            assert_eq!(context.foreign_table(&new).unwrap().id(), id);
            let binding = context.foreign_table_binding(id).unwrap();
            assert_eq!(binding.name(), &new);
            assert_eq!(binding.definition().options().len(), 1);
            assert_eq!(
                binding.definition().server().unwrap(),
                parent.foreign_server("srv").unwrap().id()
            );
            old = new;
        }
        let context = schema_postgres(
            "ALTER FOREIGN TABLE moved.h OPTIONS (SET remote 'changed')",
            context,
        )?;
        let binding = context.foreign_table_binding(id).unwrap();
        assert_eq!(binding.name(), &old);
        assert_eq!(
            context.foreign_table(&old).unwrap().options()[0].value(),
            "changed"
        );
        assert!(
            context
                .foreign_table(&FullName::with_schema("dst", "h"))
                .is_none()
        );
        assert_eq!(parent.foreign_table_binding(id).unwrap().name(), &f);
        assert!(parent.foreign_table(&old).is_none());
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
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let catalog = &mut context.inner.catalog;
        let Some(binding) = catalog.foreign_table_binding(*self) else {
            return Ok(());
        };
        let name = binding.name().clone();
        let table = binding.definition().clone();
        catalog.sync_inheritance(
            &DependencyIdentity::ForeignTable(*self),
            table.parents(),
            &[],
        );
        if let Some(parent) = table.partition_parent() {
            catalog.sync_partitions(
                &DependencyIdentity::ForeignTable(*self),
                std::slice::from_ref(parent),
                &[],
            );
        }
        let member = OwnershipIdentity::named(ObjectKind::FOREIGN_TABLE, &name);
        if let Some(extension) = catalog.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            catalog.apply_extension_membership(&change);
        }
        if let Some(id) = catalog.type_id_impl(&name) {
            catalog.remove_named_type(id, source)?;
        }
        if catalog
            .foreign_tables
            .remove(&name, table, source.into())
            .is_none()
        {
            return AnalysisError::raise_unexpected_input("missing foreign table during removal");
        }
        catalog.renamed_relations.insert(name);
        context.clear_dependencies(&DependencyIdentity::ForeignTable(*self));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, ForeignServerInfoRead, ForeignTableInfoRead,
            ObjectInfoRead, ParseContext, TypeInfoRead, dependency::DependencyIdentity,
        },
        names::{FullName, SchemaName},
        sem::{OwnershipIdentity, RemovalCause},
        test_helpers::{
            apply_ownership_sql, ownership_context, schema_creation_child as child, schema_postgres,
        },
    };

    #[test]
    fn foreign_table_cascade_preserves_frozen_parent() -> testresult::TestResult {
        let parent = schema_postgres(
            "
CREATE EXTENSION wrappers;
CREATE EXTENSION tables;
CREATE FOREIGN DATA WRAPPER wrapper;
ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER wrapper;
CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
CREATE FOREIGN TABLE remote_data(i integer NOT NULL) SERVER srv OPTIONS (remote 'data');
ALTER EXTENSION tables ADD FOREIGN TABLE remote_data;
",
            ownership_context(),
        )?
        .freeze();
        let name = FullName::with_schema("public", "remote_data");
        let id = parent.foreign_table(&name).unwrap().id();
        let target = DependencyIdentity::foreign_server(parent.foreign_server("srv").unwrap().id());
        let dependent = DependencyIdentity::ForeignTable(id);
        assert!(parent.dependency_targets(&dependent).contains(&target));
        assert!(
            parent
                .direct_dependents(&target)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        let member = OwnershipIdentity::named(ObjectKind::FOREIGN_TABLE, &name);
        let restricted =
            apply_ownership_sql(child(parent.clone()), "DROP EXTENSION wrappers RESTRICT")?
                .into_context();
        assert_eq!(restricted.problems().len(), 1);
        assert_eq!(restricted.extension_membership(&member), Some("tables"));
        assert!(restricted.foreign_server("srv").is_some());
        assert!(restricted.dependency_targets(&dependent).contains(&target));
        let sql = "DROP EXTENSION wrappers CASCADE";
        let removed = schema_postgres(sql, child(parent.clone()))?;
        let (definition, deletion) = removed.catalog().foreign_tables.deleted(&name).unwrap();
        let RemovalCause::Extension(Some(cause)) = &deletion.cause else {
            panic!("expected DROP EXTENSION");
        };
        for location in [cause, deletion.source.as_ref().unwrap()] {
            assert_eq!(location.source_path(), std::path::Path::new("schema.sql"));
            assert_eq!(location.span().offset(), 0);
            assert_eq!(location.span().len(), sql.len());
        }
        assert_eq!(
            definition.server().unwrap(),
            parent.foreign_server("srv").unwrap().id()
        );
        assert_eq!(
            definition
                .columns()
                .named_columns()
                .next()
                .unwrap()
                .0
                .as_str(),
            "i"
        );
        assert_eq!(
            DependencyIdentity::foreign_table(definition.id()),
            dependent
        );
        assert_eq!(definition.options()[0].name(), "remote");
        assert_eq!(definition.options()[0].value(), "data");
        assert!(!removed.extension_exists("tables"));
        assert_eq!(removed.extension_membership(&member), None);
        assert!(removed.foreign_table_by_id(id).is_none());
        assert!(removed.foreign_table(&name).is_none());
        assert!(removed.get_type_impl(&name).is_none());
        assert!(removed.dependency_targets(&dependent).is_empty());
        assert_eq!(parent.extension_membership(&member), Some("tables"));
        assert!(parent.foreign_table_by_id(id).is_some());
        assert!(parent.get_type_impl(&name).is_some());
        let recreated = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper; CREATE SERVER srv FOREIGN DATA WRAPPER wrapper; CREATE FOREIGN TABLE remote_data(i text) SERVER srv;",
            removed,
        )?;
        let fresh = recreated.foreign_table(&name).unwrap().id();
        assert_ne!(fresh, id);
        assert_eq!(
            recreated.foreign_table_binding(fresh).unwrap().name(),
            &name
        );
        assert!(recreated.foreign_table_by_id(id).is_none());
        Ok(())
    }

    #[test]
    fn script_member_detaches_and_rejoins_before_direct_drop() -> testresult::TestResult {
        let mut context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER w; CREATE SERVER srv FOREIGN DATA WRAPPER w;",
            ownership_context(),
        )?;
        context.enter_extension_script("tables", Some("public"));
        let parent =
            schema_postgres("CREATE FOREIGN TABLE f(i int) SERVER srv;", context)?.freeze();
        let name = FullName::with_schema("public", "f");
        let member = OwnershipIdentity::named(ObjectKind::FOREIGN_TABLE, &name);
        let table = DependencyIdentity::ForeignTable(parent.foreign_table(&name).unwrap().id());
        let extension = DependencyIdentity::Extension("tables".to_owned());
        assert_eq!(parent.extension_membership(&member), Some("tables"));
        assert!(parent.dependency_targets(&table).contains(&extension));
        assert!(parent.dependency_targets(&extension).contains(&table));
        let detached = schema_postgres(
            "ALTER EXTENSION tables DROP FOREIGN TABLE public.f",
            child(parent),
        )?;
        assert_eq!(detached.extension_membership(&member), None);
        assert!(!detached.dependency_targets(&table).contains(&extension));
        assert!(!detached.dependency_targets(&extension).contains(&table));
        assert!(
            detached
                .dependency_targets(&table)
                .contains(&DependencyIdentity::foreign_server(
                    detached.foreign_server("srv").unwrap().id()
                ))
        );
        assert!(detached.get_type_impl(&name).is_some());
        let array = FullName::with_schema("public", "_f");
        assert!(detached.array_type_by_catalog_name(&array).is_some());
        let attached = schema_postgres(
            "ALTER EXTENSION tables ADD FOREIGN TABLE f; CREATE VIEW v AS SELECT i FROM f;",
            detached,
        )?
        .freeze();
        let rejected =
            apply_ownership_sql(child(attached.clone()), "DROP EXTENSION tables RESTRICT")?
                .into_context();
        assert_eq!(rejected.problems().len(), 1);
        assert_eq!(rejected.extension_membership(&member), Some("tables"));
        let sql = "DROP EXTENSION tables CASCADE";
        let removed = schema_postgres(sql, child(attached))?;
        let (definition, deletion) = removed.catalog().foreign_tables.deleted(&name).unwrap();
        let RemovalCause::Extension(Some(cause)) = &deletion.cause else {
            panic!("expected DROP EXTENSION");
        };
        for location in [cause, deletion.source.as_ref().unwrap()] {
            assert_eq!(location.source_path(), std::path::Path::new("schema.sql"));
            assert_eq!(location.span().offset(), 0);
            assert_eq!(location.span().len(), sql.len());
        }
        assert_eq!(
            definition.server().unwrap(),
            removed.foreign_server("srv").unwrap().id()
        );
        assert_eq!(
            definition
                .columns()
                .named_columns()
                .next()
                .unwrap()
                .0
                .as_str(),
            "i"
        );
        assert_eq!(DependencyIdentity::foreign_table(definition.id()), table);
        assert!(removed.foreign_server("srv").is_some());
        assert!(removed.array_type_by_catalog_name(&array).is_none());
        assert!(removed.foreign_table(&name).is_none());
        assert!(removed.get_type_impl(&name).is_none());
        assert_eq!(removed.extension_membership(&member), None);
        assert!(
            removed
                .object_kind(&FullName::with_schema("public", "v"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn foreign_table_membership_respects_relation_shadowing() -> testresult::TestResult {
        let mut context = schema_postgres(
            "CREATE EXTENSION ext; CREATE FOREIGN DATA WRAPPER w;
             CREATE SERVER srv FOREIGN DATA WRAPPER w;
             CREATE SCHEMA remote; CREATE TABLE public.f(i int);
             CREATE FOREIGN TABLE remote.f(i int) SERVER srv;",
            ownership_context(),
        )?;
        context.set_search_path(&[SchemaName::from("public"), SchemaName::from("remote")]);
        let parent = context.freeze();
        let member = OwnershipIdentity::named(
            ObjectKind::FOREIGN_TABLE,
            &FullName::with_schema("remote", "f"),
        );
        let rejected = apply_ownership_sql(
            child(parent.clone()),
            "ALTER EXTENSION ext ADD FOREIGN TABLE f",
        )?
        .into_context();
        assert_eq!(rejected.problems().len(), 1);
        assert_eq!(rejected.extension_membership(&member), None);
        let attached = schema_postgres(
            "ALTER EXTENSION ext ADD FOREIGN TABLE remote.f",
            child(parent),
        )?;
        assert_eq!(attached.extension_membership(&member), Some("ext"));
        Ok(())
    }
}
