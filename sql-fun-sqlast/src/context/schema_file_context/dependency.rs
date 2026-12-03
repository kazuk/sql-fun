use std::{collections::HashSet, sync::Arc};

use crate::{
    context::{
        BaseParseContext, SchemaFileContext,
        dependency::{DependencyIdentity, DependencyKind, DependencyRegistration},
    },
    sem::{AlterTable, AnalysisError},
};

impl SchemaFileContext {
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

    pub(super) fn dependency_removals(
        &self,
        target: &DependencyIdentity,
        cascade: bool,
    ) -> Option<Vec<DependencyRegistration>> {
        let mut visited = HashSet::from([target.clone()]);
        let mut ordered = Vec::new();
        self.collect_dependency_removals(target, cascade, &mut visited, &mut ordered);
        let blocked = !cascade
            && visited.iter().any(|identity| {
                self.registered_dependents(identity)
                    .iter()
                    .any(|edge| !visited.contains(edge.dependent()))
            });
        if blocked { None } else { Some(ordered) }
    }

    fn collect_dependency_removals(
        &self,
        target: &DependencyIdentity,
        cascade: bool,
        visited: &mut HashSet<DependencyIdentity>,
        ordered: &mut Vec<DependencyRegistration>,
    ) {
        for edge in self.registered_dependents(target) {
            if (cascade || edge.kind() == DependencyKind::Owned)
                && visited.insert(edge.dependent().clone())
            {
                self.collect_dependency_removals(edge.dependent(), cascade, visited, ordered);
                ordered.push(edge.clone());
            }
        }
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
        removals: Vec<DependencyRegistration>,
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
            BaseParseContext, ParseContext, SchemaFileContext,
            dependency::{
                CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            },
        },
        names::{FullName, TableName},
        sem::{AlterTable, AnalysisError},
        test_helpers::{checks, schema_layer},
    };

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
            context = checks::apply(context, sql)?.into_context();
            let table = context.get_table(&name).unwrap();
            assert!(table.constraint("positive").is_some());
            assert!(table.alter_statements().is_empty());
            assert_eq!(context.registered_dependents(&target).len(), 1);
            assert_eq!(context.registered_dependents(&owned).len(), 1);
            assert_eq!(removals.load(Ordering::Relaxed), 0);
        }
        context = checks::apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT second RESTRICT",
        )?
        .into_context();
        let table = context.get_table(&name).unwrap();
        assert!(table.constraint("positive").is_some());
        assert!(table.constraint("second").is_some());
        assert!(table.alter_statements().is_empty());
        assert_eq!(context.registered_dependents(&target).len(), 1);
        assert_eq!(context.registered_dependents(&owned).len(), 1);
        assert_eq!(context.registered_dependents(&second).len(), 1);
        assert_eq!(removals.swap(0, Ordering::Relaxed), 2);

        context = checks::apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT indirect",
        )?
        .into_context();
        assert!(
            context
                .get_table(&name)
                .unwrap()
                .alter_statements()
                .is_empty()
        );
        assert_eq!(context.registered_dependents(&target).len(), 1);
        assert_eq!(context.registered_dependents(&owned).len(), 1);
        assert_eq!(removals.swap(0, Ordering::Relaxed), 2);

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
