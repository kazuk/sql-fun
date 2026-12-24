use std::sync::Arc;

use crate::{
    StringSpan,
    ast::{Dialect, ObjectKind},
    context::{
        AccessMethodInfoRead, BaseParseContext, ConversionInfoRead, EventTriggerInfoRead,
        ExtensionDefinition, ExtensionInfoRead, ForeignTableInfoRead, ObjectInfoRead,
        SequenceInfoRead, TableInfoRead, TextSearchConfigurationInfoRead,
        TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead, TypeId,
        TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyKind, DependencyRegistration},
        schema_file_context::{
            SchemaCatalog, SchemaFileContext,
            cast_info::DependentCast,
            conversion_info::DependentConversion,
            dependency::{
                DependentAccessMethod, DependentCollation, DependentNamedType, DependentOperator,
                DependentOperatorClass, DependentOperatorFamily,
            },
            event_trigger_info::DependentEventTrigger,
            foreign_data_info::DependentForeignData,
            func_info::DependentRoutine,
            language_info::DependentLanguage,
            sequence_info::OwnedSequence,
            table_info::DependentTable,
            text_search_configuration_info::DependentTextSearchConfiguration,
            text_search_dictionary_info::DependentTextSearchDictionary,
            text_search_parser_info::DependentTextSearchParser,
            text_search_template_info::DependentTextSearchTemplate,
            transform_info::DependentTransform,
            view_info::DependentView,
        },
    },
    names::FullName,
    sem::{
        AnalysisError, CreateCompositeType, CreateIndex, CreateSequence, CreateTable,
        ExtensionMembershipChange, Kind, OwnershipIdentity, TypeDefinition, ViewLike,
    },
};

impl ObjectInfoRead for SchemaCatalog {
    fn schema_privilege_targets(&self, schema: &str) -> Vec<FullName> {
        let mut targets = self.base.schema_privilege_targets(schema);
        targets.retain(|key| {
            !self.renamed_relations.contains(key)
                && !self.view_tombstones.contains_key(key)
                && !self.foreign_tables.contains_key(key)
        });
        let foreign = self
            .foreign_tables
            .iter()
            .filter_map(|(key, table)| table.as_ref().map(|_| key));
        for key in self
            .tables
            .local_keys()
            .chain(self.views.local_keys())
            .chain(foreign)
        {
            if key
                .schema()
                .is_some_and(|part| part.canonical().as_str() == schema)
                && !self.renamed_relations.contains(key)
                && !self.view_tombstones.contains_key(key)
                && !targets.contains(key)
            {
                targets.push(key.clone());
            }
        }
        targets
    }

    fn tablespace_candidates(&self, space: &str) -> Vec<FullName> {
        let mut targets = self.base.tablespace_candidates(space);
        targets.retain(|key| {
            !self.renamed_relations.contains(key)
                && !self.view_tombstones.contains_key(key)
                && self.views.get(key).is_none()
        });
        for key in self.views.local_keys() {
            if let Some(binding) = self.get_view_impl(key)
                && let Some(view) = binding.materialized_definition()
                && view.tablespace().is_none_or(|current| current == space)
            {
                targets.push(key.clone());
            }
        }
        targets
    }

    fn constraint_owners(&self, target: &FullName, name: &str) -> Vec<FullName> {
        let mut targets = self.base.constraint_owners(target, name);
        targets.retain(|key| {
            self.get_table_impl(key)
                .is_some_and(|table| table.has_stored_constraint_name(name))
        });
        for key in self.tables.local_keys() {
            if key != target
                && key.schema() == target.schema()
                && key.catalog() == target.catalog()
                && self
                    .get_table_impl(key)
                    .is_some_and(|table| table.has_stored_constraint_name(name))
                && !targets.contains(key)
            {
                targets.push(key.clone());
            }
        }
        targets
    }

    fn object_kind(&self, name: &FullName) -> Option<Kind> {
        let name = self.relation_identity(name);
        if self.renamed_relations.contains(&name) || self.view_tombstones.contains_key(&name) {
            return None;
        }
        let kind = if let Some(kind) = self.objects.get(&name.to_string()) {
            Some(*kind)
        } else {
            self.base.object_kind(&name)
        };
        kind.filter(|kind| *kind != Kind::index() || !self.dropped_indexes.contains(&name))
    }
}
impl ExtensionInfoRead for SchemaCatalog {
    fn extension_exists(&self, name: &str) -> bool {
        !self.dropped_extensions.contains(name)
            && (self.installed_extensions.contains_key(name)
                || self.extensions.contains(name)
                || self.base.extension_exists(name))
    }

    fn extension_schema(&self, name: &str) -> Option<&str> {
        if self.dropped_extensions.contains(name) {
            return None;
        }
        match self.installed_extensions.get(name) {
            Some(schema) => schema.as_deref(),
            None => match self.extensions.get(name) {
                Some(extension) => extension.schema(),
                None => self.base.extension_schema(name),
            },
        }
    }

    fn extension_definition(&self, name: &str) -> Option<ExtensionDefinition<'_>> {
        if self.dropped_extensions.contains(name) {
            return None;
        }
        let declaration = self.extensions.get(name);
        if let Some(schema) = self.installed_extensions.get(name) {
            Some(ExtensionDefinition::new(declaration, schema.as_deref()))
        } else if let Some(declaration) = declaration {
            Some(ExtensionDefinition::new(
                Some(declaration),
                declaration.schema(),
            ))
        } else {
            self.base.extension_definition(name)
        }
    }

    fn extension_membership_history(
        &self,
        member: &OwnershipIdentity,
    ) -> &[ExtensionMembershipChange] {
        if let Some(history) = self.extension_memberships.get(member) {
            history
        } else {
            self.base.extension_membership_history(member)
        }
    }
}

#[cfg(test)]
mod extension_definition_tests {
    use crate::{
        context::{ExtensionInfoRead, ParseContext},
        test_helpers::schema_creation,
    };

    #[test]
    fn drop_masks_local_and_inherited_extension_definitions() -> testresult::TestResult {
        let parent =
            schema_creation::postgres("CREATE EXTENSION inherited WITH SCHEMA public;")?.freeze();
        let child = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "CREATE EXTENSION owned WITH SCHEMA public;",
        )?;
        assert!(child.extension_definition("owned").is_some());
        assert!(child.extension_definition("inherited").is_some());

        let dropped = schema_creation::apply(child, "DROP EXTENSION inherited, owned;")?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        assert!(dropped.extension_definition("inherited").is_none());
        assert!(dropped.extension_definition("owned").is_none());
        assert!(parent.extension_definition("inherited").is_some());

        let recreated = schema_creation::apply(
            dropped,
            "CREATE SCHEMA replacement; CREATE EXTENSION inherited WITH SCHEMA replacement;",
        )?;
        let definition = recreated.extension_definition("inherited").unwrap();
        assert_eq!(
            definition.declaration().unwrap().schema(),
            Some("replacement")
        );
        assert_eq!(definition.schema(), Some("replacement"));
        Ok(())
    }
}

impl SchemaCatalog {
    // SQLite folds ASCII identifiers even when quoted. Canonical Display still
    // encodes component boundaries after dialect-specific identity normalization.
    pub(super) fn relation_identity(&self, name: &FullName) -> FullName {
        if Dialect::from(self.metadata()) == Dialect::sqlite() {
            name.sqlite_identity()
        } else {
            name.clone()
        }
    }
    pub(super) fn store_table(&mut self, name: &FullName, definition: &CreateTable) {
        let name = self.relation_identity(name);
        if self.get_table_impl(&name).is_none() {
            self.renamed_types.remove(&name);
        }
        self.renamed_relations.remove(&name);

        self.view_tombstones.remove(&name);
        if Dialect::from(self.metadata()) == Dialect::postgres() {
            let previous = self
                .get_table_impl(&name)
                .into_iter()
                .flat_map(|table| table.declared_columns().explicit_postgres_collations())
                .map(|(column, collation)| (column.clone(), collation.clone()))
                .collect();
            self.sync_table_column_collations(previous, definition);
        }
        self.tables.insert_create_table(&name, definition.clone());
        self.objects.insert(&name.to_string(), Kind::table());
    }
    pub(super) fn store_view(
        &mut self,
        name: &FullName,
        definition: &ViewLike,
    ) -> Result<(), AnalysisError> {
        self.store_view_with_type(name, definition, self.type_id_impl(name))
    }

    pub(super) fn store_view_with_type(
        &mut self,
        name: &FullName,
        definition: &ViewLike,
        row_type_id: Option<TypeId>,
    ) -> Result<(), AnalysisError> {
        let name = self.relation_identity(name);
        let row_type = if Dialect::from(self.metadata()) == Dialect::postgres() {
            Some(
                CreateCompositeType::new(
                    &name,
                    &definition.result_columns().composite_field_collection()?,
                )
                .with_creation_location(definition.creation_location()),
            )
        } else {
            None
        };
        self.register_view_dependencies(&name, definition)?;
        if row_type.is_some()
            && let Some(previous) = self.get_view_impl(&name)
        {
            let columns = previous.column_dependencies().collect::<Vec<_>>();
            self.clear_view_column_types(columns);
        }
        self.renamed_relations.remove(&name);
        self.renamed_types.remove(&name);
        self.view_tombstones.remove(&name);
        self.views.insert(&name, definition);
        if let Some(row_type) = row_type {
            self.types
                .store_definition(&name, TypeDefinition::from(&row_type), row_type_id);
            self.register_view_types(&name, definition.id(), &row_type.get_column_collection());
        }
        let kind = if definition.is_materialized() {
            Kind::materialized_view()
        } else {
            Kind::view()
        };
        self.objects.insert(&name.to_string(), kind);
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod test_sqlite_view_storage {
    use crate::{
        context::{BaseParseContext, TableInfoRead, ViewInfoRead, dependency::DependencyIdentity},
        names::FullName,
        sem::ViewLike,
        test_helpers::column_rename::{sqlite, sqlite_schema},
    };

    #[test]
    fn records_each_link_in_a_view_chain() -> testresult::TestResult {
        let context = sqlite_schema(&[
            "CREATE TABLE t(a, b)",
            "CREATE VIEW v AS SELECT a, a AS fixed FROM t",
            "CREATE VIEW w AS SELECT a FROM v",
            "CREATE VIEW rows_only AS SELECT 1 AS x FROM t",
        ])?;
        let table = context
            .get_table_impl(&FullName::with_schema("main", "t"))
            .unwrap()
            .id();
        let view = context
            .get_view_impl(&FullName::with_schema("main", "v"))
            .unwrap()
            .id();
        let downstream = FullName::with_schema("main", "w");
        let rows = context
            .get_view_impl(&FullName::with_schema("main", "rows_only"))
            .unwrap()
            .id();
        let w = context.get_view_impl(&downstream).unwrap().id();
        for (target, dependent) in [
            (DependencyIdentity::Table(table), rows),
            (DependencyIdentity::TableColumn(table, "a".into()), view),
            (DependencyIdentity::ViewColumn(view, "a".into()), w),
        ] {
            assert!(
                context
                    .direct_dependents(&target)
                    .iter()
                    .any(|edge| edge.dependent() == &DependencyIdentity::view(dependent)),
                "{target:?}"
            );
        }
        let unused = DependencyIdentity::TableColumn(table, "b".into());
        assert!(
            context
                .direct_dependents(&unused)
                .iter()
                .all(|edge| edge.dependent() != &DependencyIdentity::view(view))
        );
        Ok(())
    }

    #[test]
    fn replacement_and_drop_remove_obsolete_sources() -> testresult::TestResult {
        let mut context = sqlite_schema(&[
            "CREATE TABLE t(a, b)",
            "CREATE VIEW v AS SELECT a AS x FROM t",
            "CREATE VIEW source AS SELECT b AS x FROM t",
        ])?;
        let name = FullName::with_schema("main", "v");
        let view = context.get_view_impl(&name).unwrap();
        let id = DependencyIdentity::view(view.id());
        let source = context
            .get_view_impl(&FullName::with_schema("main", "source"))
            .unwrap();
        let replacement =
            ViewLike::replacement(&view.with_rule_query(source.query()).unwrap(), view);
        let table = context
            .get_table_impl(&FullName::with_schema("main", "t"))
            .unwrap()
            .id();
        let a = DependencyIdentity::TableColumn(table, "a".into());
        let b = DependencyIdentity::TableColumn(table, "b".into());
        assert!(!context.dependency_targets(&id).contains(&b));
        context.inner.catalog.store_view(&name, &replacement)?;
        assert!(!context.dependency_targets(&id).contains(&a));
        assert!(context.dependency_targets(&id).contains(&b));
        let dropped = sqlite(context, "DROP VIEW v")?.into_context();
        assert!(dropped.get_view_impl(&name).is_none());
        assert!(dropped.dependency_targets(&id).is_empty());
        let recreated = sqlite(dropped, "CREATE VIEW v AS SELECT a FROM t")?;
        let new_id =
            DependencyIdentity::view(recreated.context().get_view_impl(&name).unwrap().id());
        assert_ne!(new_id, id);
        let targets = recreated.context().dependency_targets(&new_id);
        assert!(targets.contains(&a));
        assert!(!targets.contains(&b));
        Ok(())
    }
}

impl SchemaCatalog {
    pub(super) fn register_namespace(
        &mut self,
        name: &FullName,
        registration: DependencyRegistration,
    ) {
        if Dialect::from(self.metadata()) == Dialect::postgres()
            && let Some(schema) = name.schema()
        {
            self.register_dependency(
                DependencyIdentity::Schema(schema.as_str().to_owned()),
                registration,
            );
        }
    }

    pub(super) fn register_installation_schema(&mut self, name: &str, schema: Option<&str>) {
        if let Some(schema) = schema {
            self.register_dependency(
                DependencyIdentity::Schema(schema.to_owned()),
                DependencyRegistration::extension_removal(name, DependencyKind::Normal),
            );
        }
    }

    pub(super) fn store_sequence(&mut self, name: &FullName, definition: &CreateSequence) {
        self.renamed_relations.remove(name);
        self.view_tombstones.remove(name);
        self.sequences.insert(name, definition);
        self.register_namespace(
            name,
            OwnedSequence::registration(definition.id(), DependencyKind::Normal),
        );
        self.register_sequence_owner(definition);
        self.objects.insert(&name.to_string(), Kind::sequence());
    }
    pub(super) fn store_index(&mut self, definition: &CreateIndex) {
        self.store_index_at(definition.name(), definition);
    }

    pub(super) fn store_index_at(&mut self, name: &FullName, definition: &CreateIndex) {
        std::sync::Arc::make_mut(&mut self.dropped_indexes).remove(name);
        self.renamed_relations.remove(name);
        self.view_tombstones.remove(name);
        self.index_names.insert(definition.id(), name.clone());
        self.indexes.insert(&name.to_string(), definition.clone());
        if !definition.is_unnamed_key() {
            self.objects.insert(&name.to_string(), Kind::index());
        }
    }
}
impl SchemaFileContext {
    pub(super) const fn creation_span(&self) -> StringSpan {
        self.inner.statement_span
    }
}

impl SchemaCatalog {
    pub(super) fn rename_extension_member(
        &mut self,
        kind: ObjectKind,
        from: &FullName,
        to: &FullName,
    ) {
        let from = OwnershipIdentity::named(kind, from);
        let to = OwnershipIdentity::named(kind, to);
        self.move_extension_member(from, to);
    }

    pub(super) fn move_extension_member(&mut self, from: OwnershipIdentity, to: OwnershipIdentity) {
        let history = self.extension_membership_history(&from).to_vec();
        if !history.is_empty() || !self.extension_membership_history(&to).is_empty() {
            // An empty local history masks the parent entry at the retired identity.
            self.extension_memberships.insert(from, Vec::new());
            self.extension_memberships.insert(to, history);
        }
    }

    pub(super) fn apply_extension_membership(&mut self, change: &ExtensionMembershipChange) {
        let Some(member) = change.member().filter(|_| change.applicable()) else {
            return;
        };
        self.extension_memberships
            .entry(member.clone())
            .or_insert_with(|| self.base.extension_membership_history(member).to_vec())
            .push(change.clone());
    }
}

impl SchemaFileContext {
    pub(super) fn member_dependency(
        &self,
        member: &OwnershipIdentity,
    ) -> Option<DependencyRegistration> {
        let name = member.name();
        match member.kind() {
            ObjectKind::SCHEMA => Some(DependencyRegistration::schema_removal(
                name.name().as_str(),
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::FOREIGN_TABLE => {
                let id = self.foreign_table(name)?.id();
                Some(DependencyRegistration::new(
                    DependencyIdentity::ForeignTable(id),
                    DependencyKind::ExtensionMember,
                    Arc::new(id),
                ))
            }
            ObjectKind::TABLE => Some(DependentTable::extension_registration(
                self.get_table_impl(name)?.id(),
            )),
            ObjectKind::SEQUENCE => Some(OwnedSequence::registration(
                self.get_sequence_impl(name)?.id(),
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::VIEW | ObjectKind::MATERIALIZED_VIEW => Some(DependentView::registration(
                self.get_view_impl(name)?.id(),
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::TYPE | ObjectKind::DOMAIN => Some(DependentNamedType::registration(
                self.type_id_impl(name)?,
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::FUNCTION | ObjectKind::PROCEDURE | ObjectKind::AGGREGATE => {
                Some(DependentRoutine::extension_registration(member))
            }
            ObjectKind::OPERATOR => DependentOperator::extension_registration(member),
            ObjectKind::EVENT_TRIGGER => {
                let trigger = self.event_trigger(name.name().as_str())?;
                Some(DependentEventTrigger::registration(
                    trigger.name(),
                    DependencyKind::ExtensionMember,
                ))
            }
            ObjectKind::FOREIGN_DATA_WRAPPER | ObjectKind::FOREIGN_SERVER => {
                DependentForeignData::extension_registration(self, member)
            }
            ObjectKind::ACCESS_METHOD => {
                let method = self.access_method(name.name().as_str())?;
                Some(DependentAccessMethod::registration(
                    method.name(),
                    DependencyKind::ExtensionMember,
                ))
            }
            ObjectKind::OPERATOR_CLASS => DependentOperatorClass::extension_registration(member),
            ObjectKind::OPERATOR_FAMILY => DependentOperatorFamily::extension_registration(member),
            ObjectKind::TEXT_SEARCH_PARSER => Some(DependentTextSearchParser::registration(
                self.text_search_parser(name)?.name(),
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::CONVERSION => Some(DependentConversion::registration(
                self.conversion(name)?.name(),
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::TEXT_SEARCH_TEMPLATE => Some(DependentTextSearchTemplate::registration(
                self.text_search_template(name)?.name(),
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::TEXT_SEARCH_CONFIGURATION => {
                Some(DependentTextSearchConfiguration::registration(
                    self.text_search_configuration(name)?,
                    DependencyKind::ExtensionMember,
                ))
            }
            ObjectKind::TEXT_SEARCH_DICTIONARY => {
                Some(DependentTextSearchDictionary::registration(
                    self.text_search_dictionary(name)?.name(),
                    DependencyKind::ExtensionMember,
                ))
            }
            ObjectKind::LANGUAGE => Some(DependentLanguage::registration(
                name,
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::TRANSFORM => DependentTransform::extension_registration(member),
            ObjectKind::COLLATION => Some(DependentCollation::registration(
                name,
                DependencyKind::ExtensionMember,
            )),
            ObjectKind::CAST => DependentCast::extension_registration(member),
            _ => None,
        }
    }

    pub(crate) fn enter_extension_script(&mut self, name: &str, schema: Option<&str>) {
        self.inner.catalog.dropped_extensions.remove(name);
        self.inner
            .catalog
            .installed_extensions
            .insert(name.to_owned(), schema.map(str::to_owned));
        self.inner
            .catalog
            .register_installation_schema(name, schema);
        self.inner.active_extension = Some(name.to_owned());
    }

    pub(super) fn record_named_extension_member(&mut self, kind: ObjectKind, name: &FullName) {
        if self.inner.active_extension.is_some() {
            self.record_extension_member(&OwnershipIdentity::named(kind, name));
        }
    }

    pub(super) fn record_extension_member(&mut self, member: &OwnershipIdentity) {
        if let Some(extension) = &self.inner.active_extension {
            let change = ExtensionMembershipChange::created(
                extension,
                member,
                self.inner.catalog.source.as_ref(),
            );
            self.update_extension_dependencies(&change);
            self.inner.catalog.apply_extension_membership(&change);
        }
    }
}

#[cfg(test)]
mod test_extension_membership_history {
    use std::path::Path;

    use crate::{
        StringSpan,
        ast::ObjectKind,
        context::{ExtensionInfoRead, MutSourcePathWithSpan, OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::{OwnershipIdentity, PgBuiltInType, SourcePathWithSpan},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };

    #[test]
    fn declared_operator_overloads_retain_extension_membership() -> testresult::TestResult {
        let mut context = ownership_context();
        context.enter_extension_script("operator_probe", Some("public"));
        for sql in [
            "CREATE FUNCTION identity(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "CREATE FUNCTION identity(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "CREATE OPERATOR %% (RIGHTARG=integer, FUNCTION=identity)",
            "CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=identity, COMMUTATOR='@#@#')",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        let catalog = context.freeze();
        let name = FullName::with_schema("public", "%%");
        let operand = PgBuiltInType::int4();
        for left in [None, Some(operand.clone())] {
            let member = OwnershipIdentity::with_arguments(
                ObjectKind::OPERATOR,
                &name,
                &[left, Some(operand.clone())],
            );
            assert_eq!(
                catalog.extension_membership(&member),
                Some("operator_probe")
            );
            assert_eq!(catalog.extension_membership_history(&member).len(), 1);
        }
        let shell = OwnershipIdentity::with_arguments(
            ObjectKind::OPERATOR,
            &FullName::with_schema("public", "@#@#"),
            &[Some(operand.clone()), Some(operand)],
        );
        assert!(catalog.extension_membership_history(&shell).is_empty());
        Ok(())
    }

    #[test]
    fn update_masks_the_parent_membership_and_retains_the_member() -> testresult::TestResult {
        let mut install = ownership_context();
        install.enter_extension_script("pg_stat_statements", Some("public"));
        let span = StringSpan::new(6, 15);
        let create = SourcePathWithSpan::new(Path::new("pg_stat_statements--1.4.sql"), &span);
        install.set_source_path_with_span(&create);
        let install = apply_ownership_sql(
            install,
            "CREATE FUNCTION pg_stat_statements_reset() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        )?
        .into_context()
        .freeze();
        let name = FullName::with_schema("public", "pg_stat_statements_reset");
        let member = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &name, &[]);
        let mut update = schema_layer(Path::new("pg_stat_statements--1.6--1.7.sql"), &install);
        let drop = SourcePathWithSpan::new(Path::new("pg_stat_statements--1.6--1.7.sql"), &span);
        update.set_source_path_with_span(&drop);
        let update = apply_ownership_sql(
            update,
            "ALTER EXTENSION pg_stat_statements DROP FUNCTION pg_stat_statements_reset()",
        )?
        .into_context()
        .freeze();
        assert_eq!(update.extension_membership(&member), None);
        assert_eq!(
            install.extension_membership(&member),
            Some("pg_stat_statements")
        );
        assert!(!update.routine_definitions(&name).is_empty());
        let history = update.extension_membership_history(&member);
        assert_eq!(history.len(), 2);
        assert!(history[0].is_add());
        assert_eq!(
            history[0].source().unwrap().source_path(),
            create.source_path()
        );
        assert!(!history[1].is_add());
        assert_eq!(
            history[1].source().unwrap().source_path(),
            drop.source_path()
        );
        let child = schema_layer(Path::new("repeat.sql"), &update);
        let rejected = apply_ownership_sql(
            child,
            "ALTER EXTENSION pg_stat_statements DROP FUNCTION pg_stat_statements_reset()",
        )?;
        assert_eq!(rejected.context().problems().len(), 1);
        assert_eq!(
            rejected
                .context()
                .extension_membership_history(&member)
                .len(),
            2
        );
        let child = apply_ownership_sql(
            rejected.into_context(),
            "ALTER EXTENSION pg_stat_statements ADD FUNCTION pg_stat_statements_reset()",
        )?
        .into_context();
        assert_eq!(
            child.extension_membership(&member),
            Some("pg_stat_statements")
        );
        assert_eq!(child.extension_membership_history(&member).len(), 3);
        assert_eq!(update.extension_membership(&member), None);
        Ok(())
    }
}

#[cfg(test)]
mod test_renamed_extension_membership {
    use std::path::Path;

    use crate::{
        ast::ObjectKind,
        context::{ExtensionInfoRead, MutSourcePathWithSpan, ParseContext},
        names::FullName,
        sem::{OwnershipIdentity, SemAst},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer, source_span,
        },
    };

    #[test]
    fn rename_moves_inherited_membership_and_preserves_history() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE EXTENSION ext",
            "CREATE TABLE public.t (id integer)",
            "ALTER EXTENSION ext ADD TABLE public.t",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let parent = context.freeze();
        let old =
            OwnershipIdentity::named(ObjectKind::TABLE, &FullName::with_schema("public", "t"));
        let new =
            OwnershipIdentity::named(ObjectKind::TABLE, &FullName::with_schema("public", "u"));
        let mut child = schema_layer(Path::new("rename.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        let renamed =
            apply_ownership_sql(child, "ALTER TABLE public.t RENAME TO u")?.into_context();
        assert_eq!(renamed.extension_membership(&old), None);
        assert_eq!(renamed.extension_membership(&new), Some("ext"));
        assert_eq!(parent.extension_membership(&old), Some("ext"));
        assert_eq!(parent.extension_membership(&new), None);
        assert_eq!(
            renamed.extension_membership_history(&new)[0].member(),
            Some(&old)
        );
        let detached = apply_ownership_sql(renamed, "ALTER EXTENSION ext DROP TABLE public.u")?;
        let SemAst::ExtensionMembership(change) = detached.ast() else {
            panic!("expected analyzed membership");
        };
        assert!(change.applicable());
        assert_eq!(detached.context().extension_membership(&new), None);
        assert_eq!(
            detached.context().extension_membership_history(&new).len(),
            2
        );
        Ok(())
    }
}
