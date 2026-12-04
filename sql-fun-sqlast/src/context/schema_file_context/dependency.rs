use std::sync::Arc;

use crate::{
    ast::Dialect,
    context::{
        BaseParseContext, ParseContext, SchemaFileContext, TableInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
        },
    },
    names::FullName,
    sem::{AlterTable, AnalysisError, CreateIndex, CreateTable, ForeignKeyColumnConstraint},
};

#[derive(Debug)]
struct OwnedIndex(FullName);

impl CatalogDependent for OwnedIndex {
    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: &AlterTable,
    ) -> Result<(), AnalysisError> {
        Arc::make_mut(&mut context.catalog.dropped_indexes).insert(self.0.clone());
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ForeignKeyIdentity {
    Table(String),
    Inline(String),
    UnnamedInline(usize),
}

impl ForeignKeyIdentity {
    fn inline(key: &ForeignKeyColumnConstraint) -> Option<Self> {
        match key.name() {
            Some(name) => Some(Self::Inline(name.to_owned())),
            None => key.catalog_slot().map(Self::UnnamedInline),
        }
    }

    fn dependency(&self, table: &FullName) -> DependencyIdentity {
        match self {
            Self::Table(name) | Self::Inline(name) => {
                DependencyIdentity::Constraint(table.clone(), name.clone())
            }
            Self::UnnamedInline(slot) => DependencyIdentity::InlineForeignKey(table.clone(), *slot),
        }
    }
}

#[derive(Debug)]
struct RegisteredForeignKey {
    table: FullName,
    identity: ForeignKeyIdentity,
}

impl CatalogDependent for RegisteredForeignKey {
    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: &AlterTable,
    ) -> Result<(), AnalysisError> {
        let Some(mut table) = context.get_table_impl(&self.table).cloned() else {
            return AnalysisError::raise_unexpected_none("dependent foreign key table");
        };
        let record_history = source
            .resolved_target()
            .is_none_or(|target| target.full_name() != &self.table);
        let removed = match &self.identity {
            ForeignKeyIdentity::Inline(name) => {
                table.remove_catalog_inline_foreign_key(Some(name), None, source, record_history)
            }
            ForeignKeyIdentity::UnnamedInline(slot) => {
                table.remove_catalog_inline_foreign_key(None, Some(*slot), source, record_history)
            }
            ForeignKeyIdentity::Table(name) => {
                table.remove_catalog_foreign_key(name, source, record_history)
            }
        };
        if !removed {
            return AnalysisError::raise_unexpected_none("dependent foreign key");
        }
        context.catalog.store_table(&self.table, &table);
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn store_created_index(&mut self, index: &CreateIndex) {
        self.catalog.store_index(index);
        self.register_index_owner(index);
    }

    pub(super) fn register_index_owner(&mut self, index: &CreateIndex) {
        if self.dialect() == Dialect::postgres()
            && let Some((table, constraint)) = index.owning_constraint()
        {
            self.register_dependency(
                DependencyIdentity::Constraint(table.clone(), constraint.to_owned()),
                DependencyRegistration::new(
                    DependencyIdentity::Index(index.name().clone()),
                    DependencyKind::Owned,
                    Arc::new(OwnedIndex(index.name().clone())),
                ),
            );
        }
    }

    pub(super) fn register_new_foreign_keys(
        &mut self,
        name: &FullName,
        table: &CreateTable,
        previous: Option<&CreateTable>,
    ) -> Result<(), AnalysisError> {
        if self.dialect() != Dialect::postgres() {
            return Ok(());
        }
        for (identity, key) in table.catalog_foreign_keys() {
            if previous.is_some_and(|previous| {
                previous
                    .catalog_foreign_keys()
                    .any(|(existing, _)| existing == identity)
            }) {
                continue;
            }
            if let Some(index) = key.select_supporting_index(self)? {
                self.register_foreign_key(
                    index,
                    name,
                    ForeignKeyIdentity::Table(identity.to_owned()),
                );
            }
        }
        for key in table.catalog_inline_foreign_keys() {
            let Some(identity) = ForeignKeyIdentity::inline(key) else {
                continue;
            };
            if previous.is_some_and(|previous| {
                previous
                    .catalog_inline_foreign_keys()
                    .filter_map(ForeignKeyIdentity::inline)
                    .any(|existing| existing == identity)
            }) {
                continue;
            }
            if let Some(index) = key.select_supporting_index(self)? {
                self.register_foreign_key(index, name, identity);
            }
        }
        Ok(())
    }

    fn register_foreign_key(
        &mut self,
        index: FullName,
        name: &FullName,
        identity: ForeignKeyIdentity,
    ) {
        self.register_dependency(
            DependencyIdentity::Index(index),
            DependencyRegistration::new(
                identity.dependency(name),
                DependencyKind::Normal,
                Arc::new(RegisteredForeignKey {
                    table: name.clone(),
                    identity,
                }),
            ),
        );
    }

    pub(super) fn rename_foreign_key_owners(
        &mut self,
        old: &FullName,
        new: &FullName,
        table: &CreateTable,
    ) {
        for identity in table
            .catalog_foreign_keys()
            .map(|(name, _)| ForeignKeyIdentity::Table(name.to_owned()))
            .chain(
                table
                    .catalog_inline_foreign_keys()
                    .filter_map(ForeignKeyIdentity::inline),
            )
        {
            let dependent = identity.dependency(old);
            for target in self.dependency_targets(&dependent).to_vec() {
                if let DependencyIdentity::Index(index) = &target {
                    self.unregister_dependency(&target, &dependent);
                    self.register_foreign_key(index.clone(), new, identity.clone());
                }
            }
        }
    }

    /// Register an edge on a dependency target resolved by the dependent's creator.
    pub fn register_dependency(
        &mut self,
        target: DependencyIdentity,
        registration: DependencyRegistration,
    ) {
        let mut dependents = self.registered_dependents(&target).to_vec();
        dependents.retain(|edge| edge.dependent() != registration.dependent());
        let dependent = registration.dependent().clone();
        let mut targets = self.dependency_targets(&dependent).to_vec();
        if !targets.contains(&target) {
            targets.push(target.clone());
        }
        dependents.push(registration);
        let dependencies = Arc::make_mut(&mut self.catalog.dependencies);
        dependencies.replace_sources(dependent, targets);
        dependencies.replace(target, dependents);
    }

    /// Remove a specific edge from the effective catalog.
    pub fn unregister_dependency(
        &mut self,
        target: &DependencyIdentity,
        dependent: &DependencyIdentity,
    ) {
        let mut dependents = self.registered_dependents(target).to_vec();
        dependents.retain(|edge| edge.dependent() != dependent);
        let mut targets = self.dependency_targets(dependent).to_vec();
        targets.retain(|candidate| candidate != target);
        let dependencies = Arc::make_mut(&mut self.catalog.dependencies);
        dependencies.replace(target.clone(), dependents);
        dependencies.replace_sources(dependent.clone(), targets);
    }

    pub(super) fn clear_dependencies(&mut self, identity: &DependencyIdentity) {
        for target in self.dependency_targets(identity).to_vec() {
            self.unregister_dependency(&target, identity);
        }
        for edge in self.registered_dependents(identity).to_vec() {
            self.unregister_dependency(identity, edge.dependent());
        }
    }

    pub(super) fn apply_dependency_removals(
        &mut self,
        removals: &[DependencyRegistration],
        statement: &AlterTable,
    ) -> Result<(), AnalysisError> {
        for edge in removals {
            edge.remove(self, statement)?;
            self.clear_dependencies(edge.dependent());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use crate::{
        ast::Dialect,
        context::{
            BaseParseContext, IndexInfoRead, ParseContext, SchemaFileContext,
            dependency::{
                CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            },
        },
        names::{ColumnName, FullName, TableName},
        sem::{AlterTable, AnalysisError},
        test_helpers::{checks, schema_layer},
    };

    #[test]
    fn dropping_an_owned_index_masks_a_frozen_definition() -> testresult::TestResult {
        let base = checks::apply(
            checks::context(Dialect::postgres()),
            "CREATE TABLE items (id integer CONSTRAINT items_pk PRIMARY KEY)",
        )?
        .into_context()
        .freeze();
        let table = FullName::with_schema("public", "items");
        let index = FullName::with_schema("public", "items_pk");
        let owner = DependencyIdentity::Constraint(table.clone(), "items_pk".to_owned());
        let dependent = DependencyIdentity::Index(index.clone());
        let context = checks::apply(
            schema_layer(std::path::Path::new("alter.sql"), &base),
            "ALTER TABLE items DROP CONSTRAINT items_pk",
        )?
        .into_context();

        assert!(context.get_index_impl(&index).is_none());
        assert!(
            context
                .indexes_for_table(&TableName::from(table.clone()))
                .is_empty()
        );
        assert!(context.registered_dependents(&owner).is_empty());
        assert!(context.dependency_targets(&dependent).is_empty());
        let context =
            checks::apply(context, "CREATE TABLE items_pk (other integer)")?.into_context();
        assert!(context.get_table(&TableName::from(index.clone())).is_some());
        assert!(context.get_index_impl(&index).is_none());
        assert!(
            context
                .indexes_for_table(&TableName::from(table))
                .is_empty()
        );
        assert!(base.get_index_impl(&index).is_some());
        assert_eq!(base.dependency_targets(&dependent), &[owner]);
        Ok(())
    }

    #[test]
    fn ownership_follows_table_rename_and_same_name_replacement() -> testresult::TestResult {
        let context = checks::apply(
            checks::context(Dialect::postgres()),
            "CREATE TABLE items (id integer, code integer, CONSTRAINT items_key UNIQUE (id))",
        )?
        .into_context();
        let original = FullName::with_schema("public", "items");
        let renamed = FullName::with_schema("public", "renamed_items");
        let old_owner = DependencyIdentity::Constraint(original, "items_key".to_owned());
        let new_owner = DependencyIdentity::Constraint(renamed, "items_key".to_owned());
        let index = FullName::with_schema("public", "items_key");
        let dependent = DependencyIdentity::Index(index.clone());
        assert_eq!(
            context.dependency_targets(&dependent),
            std::slice::from_ref(&old_owner)
        );

        let context =
            checks::apply(context, "ALTER TABLE items RENAME TO renamed_items")?.into_context();
        assert!(context.registered_dependents(&old_owner).is_empty());
        assert_eq!(
            context.dependency_targets(&dependent),
            std::slice::from_ref(&new_owner)
        );
        assert_eq!(
            context.registered_dependents(&new_owner)[0].dependent(),
            &dependent
        );

        let replacement = checks::apply(
            context,
            "ALTER TABLE renamed_items DROP CONSTRAINT items_key, ADD CONSTRAINT items_key UNIQUE (code)",
        )?;
        assert!(
            replacement
                .ast()
                .alter_table_statement()
                .unwrap()
                .can_apply()
        );
        let context = replacement.into_context();
        let definition = context.get_index_impl(&index).expect("replacement index");
        assert_eq!(
            definition.key_column_names().collect::<Vec<_>>(),
            vec![&ColumnName::from("code")],
        );
        let edges = context.registered_dependents(&new_owner);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].dependent(), &dependent);
        assert_eq!(edges[0].kind(), DependencyKind::Owned);
        assert_eq!(
            context.dependency_targets(&dependent),
            std::slice::from_ref(&new_owner)
        );
        assert!(context.registered_dependents(&old_owner).is_empty());

        let context = checks::apply(
            context,
            "ALTER TABLE renamed_items DROP CONSTRAINT items_key",
        )?
        .into_context();
        assert!(context.get_index_impl(&index).is_none());
        assert!(context.registered_dependents(&new_owner).is_empty());
        assert!(context.dependency_targets(&dependent).is_empty());
        Ok(())
    }

    #[test]
    fn rejected_mixed_alter_preserves_owned_index_and_source_history() -> testresult::TestResult {
        let context = checks::apply(
            checks::context(Dialect::postgres()),
            "CREATE TABLE items (id integer, CONSTRAINT items_key UNIQUE (id))",
        )?
        .into_context();
        let context =
            checks::apply(context, "ALTER TABLE items ADD COLUMN code integer")?.into_context();
        let table = TableName::from(FullName::with_schema("public", "items"));
        let owner =
            DependencyIdentity::Constraint(table.full_name().clone(), "items_key".to_owned());
        let index = FullName::with_schema("public", "items_key");
        let dependent = DependencyIdentity::Index(index.clone());
        let prior_table = context.get_table(&table).unwrap();
        let prior_history = prior_table.alter_statements();
        assert_eq!(prior_history.len(), 1);
        let prior_source = prior_history[0].source_span().clone();
        let rejected = checks::apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT items_key, ADD COLUMN code integer",
        )?;
        assert!(!rejected.ast().alter_table_statement().unwrap().can_apply());
        let context = rejected.into_context();
        let definition = context.get_table(&table).unwrap();
        assert!(definition.constraint("items_key").is_some());
        assert!(context.get_index_impl(&index).is_some());
        assert_eq!(
            context.registered_dependents(&owner)[0].dependent(),
            &dependent
        );
        assert_eq!(
            context.dependency_targets(&dependent),
            std::slice::from_ref(&owner)
        );
        let history = definition.alter_statements();
        assert_eq!(history.len(), 1);
        assert_eq!(
            history[0].source_span().source_path(),
            prior_source.source_path()
        );
        assert_eq!(history[0].source_span().span(), prior_source.span());

        let context =
            checks::apply(context, "ALTER TABLE items DROP CONSTRAINT items_key")?.into_context();
        let definition = context.get_table(&table).unwrap();
        assert!(definition.constraint("items_key").is_none());
        assert_eq!(definition.alter_statements().len(), 2);
        assert!(context.get_index_impl(&index).is_none());
        assert!(context.registered_dependents(&owner).is_empty());
        assert!(context.dependency_targets(&dependent).is_empty());
        Ok(())
    }

    #[test]
    fn explicit_and_implicit_references_use_distinct_supporting_indexes() -> testresult::TestResult
    {
        let context = checks::apply(
            checks::context(Dialect::postgres()),
            "CREATE TABLE parent (id integer CONSTRAINT z_parent_pk PRIMARY KEY)",
        )?
        .into_context();
        let context = checks::apply(context, "CREATE UNIQUE INDEX a_parent_unique ON parent(id)")?
            .into_context();
        let child = FullName::with_schema("public", "child");
        let context = checks::apply(
            context,
            "CREATE TABLE child (id integer, CONSTRAINT fk_explicit FOREIGN KEY (id) REFERENCES parent(id), CONSTRAINT fk_implicit FOREIGN KEY (id) REFERENCES parent)",
        )?.into_context();
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            ["foreign_key_supporting_index_ambiguous"],
        );
        for (constraint, index) in [
            ("fk_explicit", "a_parent_unique"),
            ("fk_implicit", "z_parent_pk"),
        ] {
            assert_eq!(
                context.dependency_targets(&DependencyIdentity::Constraint(
                    child.clone(),
                    constraint.to_owned()
                )),
                &[DependencyIdentity::Index(FullName::with_schema(
                    "public", index
                ))],
            );
        }
        let rejected = checks::apply(
            context,
            "ALTER TABLE parent DROP CONSTRAINT z_parent_pk CASCADE, ADD COLUMN id integer",
        )?;
        assert!(!rejected.ast().alter_table_statement().unwrap().can_apply());
        let context = rejected.into_context();
        let original = context.get_table(&TableName::from(child.clone())).unwrap();
        assert!(original.constraint("fk_implicit").is_some());
        assert!(original.alter_statements().is_empty());

        let restricted = checks::apply(
            context,
            "ALTER TABLE parent DROP CONSTRAINT z_parent_pk RESTRICT",
        )?;
        assert!(
            !restricted
                .ast()
                .alter_table_statement()
                .unwrap()
                .can_apply()
        );
        let context = checks::apply(
            restricted.into_context(),
            "ALTER TABLE parent DROP CONSTRAINT z_parent_pk CASCADE",
        )?
        .into_context();
        let table = context.get_table(&TableName::from(child)).expect("child");
        assert!(table.constraint("fk_explicit").is_some());
        assert!(table.constraint("fk_implicit").is_none());
        assert_eq!(table.alter_statements().len(), 1);
        Ok(())
    }

    #[derive(Debug)]
    struct CountRemoval(Arc<AtomicUsize>);

    impl CatalogDependent for CountRemoval {
        fn remove(
            &self,
            _context: &mut SchemaFileContext,
            _source: &AlterTable,
        ) -> Result<(), AnalysisError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    #[test]
    fn restrict_and_failed_mixed_alter_preserve_registered_dependencies() -> testresult::TestResult
    {
        let mut context = checks::apply(
            checks::context(Dialect::postgres()),
            "CREATE TABLE items (id integer, CONSTRAINT positive CHECK (id = 1), CONSTRAINT second CHECK (id = 1), CONSTRAINT indirect CHECK (id = 1))",
        )?
        .into_context();
        let name = FullName::with_schema("public", "items");
        let target = DependencyIdentity::Constraint(name.clone(), "positive".to_owned());
        let owned = DependencyIdentity::Index(FullName::with_schema("public", "owned"));
        let other = DependencyIdentity::Constraint(name.clone(), "indirect".to_owned());
        let removals = Arc::new(AtomicUsize::new(0));
        context.register_dependency(
            target.clone(),
            DependencyRegistration::new(
                owned.clone(),
                DependencyKind::Owned,
                Arc::new(CountRemoval(removals.clone())),
            ),
        );
        context.register_dependency(
            owned.clone(),
            DependencyRegistration::new(
                other.clone(),
                DependencyKind::Normal,
                Arc::new(CountRemoval(removals.clone())),
            ),
        );
        let second = DependencyIdentity::Constraint(name.clone(), "second".to_owned());
        let blocker = DependencyIdentity::Index(FullName::with_schema("public", "blocking"));
        context.register_dependency(
            second.clone(),
            DependencyRegistration::new(
                blocker,
                DependencyKind::Normal,
                Arc::new(CountRemoval(removals.clone())),
            ),
        );
        let base = context.freeze();
        let mut context = schema_layer(std::path::Path::new("alter.sql"), &base);
        let name = TableName::from(name);
        for sql in [
            "ALTER TABLE items DROP CONSTRAINT positive RESTRICT",
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT missing",
        ] {
            let applied = checks::apply(context, sql)?;
            assert!(!applied.ast().alter_table_statement().unwrap().can_apply());
            context = applied.into_context();
            let table = context.get_table(&name).unwrap();
            assert!(table.constraint("positive").is_some());
            assert!(table.alter_statements().is_empty());
            assert_eq!(context.registered_dependents(&target).len(), 1);
            assert_eq!(context.registered_dependents(&owned).len(), 1);
            assert_eq!(removals.load(Ordering::Relaxed), 0);
        }
        let applied = checks::apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT second RESTRICT",
        )?;
        assert!(!applied.ast().alter_table_statement().unwrap().can_apply());
        context = applied.into_context();
        let table = context.get_table(&name).unwrap();
        assert!(table.constraint("positive").is_some());
        assert!(table.constraint("second").is_some());
        assert!(table.alter_statements().is_empty());
        assert_eq!(context.registered_dependents(&target).len(), 1);
        assert_eq!(context.registered_dependents(&owned).len(), 1);
        assert_eq!(context.registered_dependents(&second).len(), 1);
        assert_eq!(removals.load(Ordering::Relaxed), 0);

        let applied = checks::apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT indirect",
        )?;
        assert!(!applied.ast().alter_table_statement().unwrap().can_apply());
        context = applied.into_context();
        assert!(
            context
                .get_table(&name)
                .unwrap()
                .alter_statements()
                .is_empty()
        );
        assert_eq!(context.registered_dependents(&target).len(), 1);
        assert_eq!(context.registered_dependents(&owned).len(), 1);
        assert_eq!(removals.load(Ordering::Relaxed), 0);

        context = checks::apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE",
        )?
        .into_context();
        let table = context.get_table(&name).unwrap();
        assert!(table.constraint("positive").is_none());
        assert_eq!(table.alter_statements().len(), 1);
        assert!(context.registered_dependents(&target).is_empty());
        assert!(context.registered_dependents(&owned).is_empty());
        assert_eq!(removals.load(Ordering::Relaxed), 2);
        assert_eq!(context.registered_dependents(&second).len(), 1);
        assert_eq!(base.registered_dependents(&target).len(), 1);
        assert_eq!(base.registered_dependents(&owned).len(), 1);
        Ok(())
    }
}
