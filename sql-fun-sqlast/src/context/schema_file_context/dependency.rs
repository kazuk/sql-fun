use std::sync::Arc;

use crate::{
    ast::Dialect,
    context::{
        BaseParseContext, ParseContext, SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
        },
    },
    names::FullName,
    sem::{AlterTable, AnalysisError, CreateIndex},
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
        names::{FullName, TableName},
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
