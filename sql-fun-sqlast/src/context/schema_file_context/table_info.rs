use std::collections::HashSet;

use crate::{
    TrieMap,
    ast::ObjectKind,
    context::{
        BaseParseContext, ParseContext, TableInfoRead, TableInfoWrite,
        dependency::DependencyIdentity,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, AnalysisProblem, ConstraintAction,
        ConstraintChangeOutcome, CreateIndex, CreateTable, DropTable, ImplicitChange, Kind,
        problem::CreationProblem, search_path::expand_relation_search_path,
    },
};

#[derive(Clone, Debug, Default)]
pub struct TableDefinitionCollection(TrieMap<CreateTable>, Vec<FullName>);

impl TableDefinitionCollection {
    pub(super) fn append_names(&self, names: &mut Vec<FullName>) {
        for name in &self.1 {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }

    pub(super) fn sqlite_name(&self, name: &FullName) -> Option<FullName> {
        self.1
            .iter()
            .find(|candidate| candidate.sqlite_eq(name))
            .cloned()
    }

    pub(super) fn insert_create_table(&mut self, name: &FullName, create_table: &CreateTable) {
        self.0.insert(&name.to_string(), create_table.clone());
        if !self.1.contains(name) {
            self.1.push(name.clone());
        }
    }

    fn get(&self, name: &FullName) -> Option<&CreateTable> {
        self.0.get(&name.to_string())
    }
}

impl TableInfoRead for SchemaCatalog {
    fn get_table_impl(&self, key: &FullName) -> Option<&CreateTable> {
        let identity = self.relation_identity(key);
        let key = &identity;
        if self.renamed_tables.contains(key) {
            return None;
        }
        if let Some(v) = self.tables.get(key) {
            Some(v)
        } else {
            self.base.get_table_impl(key)
        }
    }
}

impl SchemaFileContext {
    fn table_for_update(&self, name: &TableName) -> Option<(FullName, CreateTable)> {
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
        changes: Vec<ImplicitChange>,
    ) -> Result<Option<Vec<CreateIndex>>, AnalysisError> {
        if let Some(indexes) = statement.addition_indexes() {
            // Addition analysis retains completed object-identity decisions.
            return Ok(Some(indexes.to_vec()));
        }
        let mut indexes = Vec::new();
        for change in changes {
            let index = change.into_index().with_table_identity(table);
            if !self.permits_relation_creation(index.name(), Kind::index(), false, false)? {
                return Ok(None);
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
                return Ok(None);
            }
            indexes.push(index);
        }
        Ok(Some(indexes))
    }

    fn apply_registered_constraint_removals(
        &mut self,
        table: &FullName,
        statement: &AlterTable,
    ) -> Result<bool, AnalysisError> {
        let mut removed_dependents = HashSet::new();
        for command in statement.commands() {
            let AlterObjSubCommand::ChangeConstraint(change) = command else {
                continue;
            };
            let identity = DependencyIdentity::Constraint(table.clone(), change.name().clone());
            if removed_dependents.contains(&identity) {
                if matches!(change.action(), ConstraintAction::Drop(options) if options.if_exists())
                {
                    continue;
                }
                self.report_analysis_problem(AnalysisProblem::AlterConstraintNotFound(
                    change.name().clone(),
                ))?;
                return Ok(false);
            }
            if change.outcome() != ConstraintChangeOutcome::Valid {
                continue;
            }
            if let ConstraintAction::Drop(options) = change.action() {
                let Some(removals) = self.dependency_removals(&identity, options.cascade()) else {
                    self.report_analysis_problem(AnalysisProblem::AlterConstraintInvalid(
                        change.name().clone(),
                        sql_fun_core::analysis_problem::AlterConstraintReason::DependentObjects,
                    ))?;
                    return Ok(false);
                };
                removed_dependents.extend(removals.iter().map(|edge| edge.dependent().clone()));
                self.apply_dependency_removals(removals, statement)?;
                self.clear_dependencies(&identity);
            }
        }
        Ok(true)
    }

    fn apply_registered_constraint_changes(
        &mut self,
        alter_table: &AlterTable,
    ) -> Result<(), AnalysisError> {
        for command in alter_table.commands() {
            let AlterObjSubCommand::ChangeConstraint(change) = command else {
                continue;
            };
            if change.outcome() == ConstraintChangeOutcome::Valid
                && !matches!(change.action(), ConstraintAction::Drop(_))
                && let Some(target) = change.table()
            {
                let identity = DependencyIdentity::Constraint(
                    target.full_name().clone(),
                    change.name().clone(),
                );
                for edge in self.registered_dependents(&identity).to_vec() {
                    edge.change_constraint(self, alter_table, change)?;
                }
            }
        }
        Ok(())
    }
}

impl TableInfoWrite for SchemaFileContext {
    #[tracing::instrument(skip(self))]
    fn apply_alter_table(mut self, alter_table: &AlterTable) -> Result<Self, AnalysisError> {
        if !alter_table.can_apply() {
            return Ok(self);
        }
        if let Some(destination) = alter_table.rename_destination() {
            return self.apply_table_rename(alter_table, destination);
        }
        if let Some(rename) = alter_table.column_rename_change() {
            return self.apply_column_rename(alter_table, rename);
        }
        let table_name = alter_table.table();
        let bound_table = alter_table.resolved_target().map(|target| {
            self.get_table_impl(target.full_name())
                .cloned()
                .map(|table| (target.full_name().clone(), table))
        });
        let table = bound_table.unwrap_or_else(|| self.table_for_update(table_name));
        let Some((key, mut table)) = table else {
            self.report_analysis_problem(AnalysisProblem::table_not_found(table_name))?;
            return Ok(self);
        };

        let previous = if alter_table.has_constraint_changes() {
            if !alter_table.commands().iter().any(|command| match command {
                AlterObjSubCommand::ChangeConstraint(change) => {
                    change.outcome() == ConstraintChangeOutcome::Valid
                }
                AlterObjSubCommand::AddColumn(addition) => !addition.is_skipped(),
                _ => true,
            }) {
                return Ok(self);
            }
            let previous = self.catalog.clone();
            if !self.apply_registered_constraint_removals(&key, alter_table)? {
                self.catalog = previous;
                return Ok(self);
            }
            if let Some(updated) = self.get_table_impl(&key) {
                table = updated.clone();
            }
            Some(previous)
        } else {
            None
        };

        if alter_table.addition_indexes().is_none()
            && let Some(name) = alter_table.conflicting_constraint(&table)
        {
            self.report_analysis_problem(AnalysisProblem::creation(CreationProblem::constraint(
                &key,
                &FullName::from_local_name(&name),
                &self.creation_span(),
            )))?;
            if let Some(previous) = previous {
                self.catalog = previous;
            }
            return Ok(self);
        }
        let implicit_changes = table.apply_alter(alter_table)?;
        table.name_explicit_not_null_constraints(&self, &key);
        if alter_table.adds_primary_key() {
            table.retain_primary_key_not_null_names(&self, &key)?;
        }
        let Some(indexes) = self.alter_indexes(alter_table, &key, implicit_changes)? else {
            if let Some(previous) = previous {
                self.catalog = previous;
            }
            return Ok(self);
        };
        table.record_added_sequences(alter_table.addition_sequences());
        self = alter_table.apply_activation_effects(self)?;
        self.catalog.store_table(&key, &table);
        if let Some(owner) = alter_table.applied_owner() {
            self.change_dependent_sequence_owners(&TableName::from(key), owner);
        }
        for index in indexes {
            self.catalog.store_index(&index);
        }
        for sequence in alter_table.addition_sequences() {
            self.catalog.store_sequence(sequence.name(), sequence);
        }
        self.apply_registered_constraint_changes(alter_table)?;
        Ok(self)
    }

    fn apply_drop_table(mut self, drop_table: &DropTable) -> Result<Self, AnalysisError> {
        let table_names = drop_table.table_names();
        for table_name in table_names {
            let Some((key, table)) = self.table_for_update(table_name) else {
                self.report_analysis_problem(AnalysisProblem::table_not_found(table_name))?;
                continue;
            };
            let mut table = table;
            table.push_drop_statement(drop_table);
            self.catalog.store_table(&key, &table);
        }
        Ok(self)
    }

    fn insert_create_table(&mut self, name: &FullName, create_table: &CreateTable) {
        self.catalog.store_table(name, create_table);
        self.record_named_extension_member(ObjectKind::TABLE, name);
    }
}

#[cfg(test)]
mod test_not_null_constraint_application {
    use crate::{
        context::{ParseContext, TableInfoRead},
        names::{FullName, SchemaName},
        sem::{Constraint, PgBuiltInType},
        test_helpers::{TestParseContext, schema_creation},
    };

    #[test]
    fn rejected_not_null_name_leaves_the_table_unchanged() -> testresult::TestResult {
        let mut base = TestParseContext::default().with_postgres_version("18");
        base.set_search_path(&[SchemaName::from("public")]);
        base.setup_type(PgBuiltInType::int4());
        let context = schema_creation::apply(
            schema_creation::child(base.freeze()),
            "CREATE TABLE t (id integer PRIMARY KEY, other integer)",
        )?;
        let name = FullName::with_schema("public", "t");
        let context = schema_creation::apply(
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
        let context = schema_creation::apply(
            schema_creation::child(base.freeze()),
            "CREATE TABLE t (id integer, other integer)",
        )?;
        let context = schema_creation::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT original NOT NULL id NOT VALID",
        )?;
        let context =
            schema_creation::apply(context, "ALTER TABLE t ALTER COLUMN id SET NOT NULL")?;
        let context = schema_creation::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT original NOT NULL id NOT VALID",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let context = schema_creation::apply(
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

        let context =
            schema_creation::apply(context, "ALTER TABLE t ALTER COLUMN id DROP NOT NULL")?;
        let context = schema_creation::apply(
            context,
            "ALTER TABLE t ADD CONSTRAINT replacement NOT NULL id",
        )?;
        let table = context.get_table_impl(&name).expect("updated table");
        assert!(table.constraint("original").is_none());
        assert!(table.constraint("replacement").is_some());
        Ok(())
    }
}

#[cfg(test)]
mod test_drop_catalog_key {
    use crate::test_helpers::schema_layer;
    use crate::test_helpers::unqualified_tables as test_helpers;
    use crate::{
        context::{BaseParseContext, ParseContext, TableInfoRead, TableInfoWrite},
        names::{FullName, TableName},
        sem::DropTable,
    };

    #[rstest::rstest]
    #[case::qualified("a.items", &["b", "a"], "a", "b")]
    #[case::unqualified("items", &["a", "b"], "a", "b")]
    #[case::reversed("items", &["b", "a"], "b", "a")]
    fn drop_copies_unqualified_declarations_under_the_resolved_catalog_key(
        #[case] target: &str,
        #[case] path: &[&str],
        #[case] selected: &str,
        #[case] other: &str,
        #[values(false, true)] inherited: bool,
    ) -> testresult::TestResult {
        let mut context = test_helpers::unqualified_tables()?;
        if inherited {
            let base = context.freeze();
            context = schema_layer(std::path::Path::new("child.sql"), &base);
        }
        test_helpers::set_search_path(&mut context, path);
        let name = TableName::from(target.parse::<FullName>()?);
        let context = context.apply_drop_table(&DropTable::new(&[name], false, false))?;

        // DROP records a statement without removing the table. Verify that its
        // local copy shadows the resolved key, not the unqualified declaration.
        let key = FullName::with_schema(selected, "items");
        assert!(context.catalog.tables.get(&key).is_some());
        assert!(
            context
                .catalog
                .tables
                .get(&"items".parse::<FullName>()?)
                .is_none()
        );
        assert!(
            context
                .get_table_impl(&FullName::with_schema(other, "items"))
                .is_some()
        );
        assert!(context.get_table(&TableName::from(key)).is_some());
        Ok(())
    }
}
