//! Apply effective relation placement to the target-side dependency graph.

use crate::context::schema_file_context::{SchemaCatalog, SchemaFileContext};
use crate::{
    catalog_objects::{Tablespace, TablespaceId},
    context::{
        BaseParseContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    sem::{AnalysisError, SemScalarExpr},
};
use std::sync::Arc;

#[derive(Debug)]
struct PlacementBlocker;

impl CatalogDependent for PlacementBlocker {
    fn remove(
        &self,
        _context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        AnalysisError::raise_unexpected_input("a tablespace placement cannot remove its member")
    }

    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        false
    }
}

impl SchemaFileContext {
    pub(super) fn replayed_tablespace(&self, temporary: bool) -> Option<TablespaceId> {
        let setting = if temporary {
            "temp_tablespaces"
        } else {
            "default_tablespace"
        };
        match self.inner.catalog.variables.get(setting) {
            Some(SemScalarExpr::Const(value)) => {
                let name = value.as_string()?;
                self.tablespace(name).map(Tablespace::id)
            }
            _ => None,
        }
    }
}

impl SchemaCatalog {
    pub(super) fn place_relation(&mut self, member: DependencyIdentity, tablespace: TablespaceId) {
        let destination = DependencyIdentity::Tablespace(tablespace);
        let previous = self
            .dependency_targets(&member)
            .iter()
            .find(|target| matches!(target, DependencyIdentity::Tablespace(_)));
        if let Some(previous) = previous {
            if previous == &destination {
                return;
            }
            self.unregister_dependency(&previous.clone(), &member);
        }
        self.register_dependency(
            destination,
            DependencyRegistration::new(
                member,
                DependencyKind::Placement,
                Arc::new(PlacementBlocker),
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{BaseParseContext, ParseContext, TableInfoRead, dependency::DependencyIdentity},
        names::FullName,
        test_helpers::{apply, postgres, schema_creation_child},
    };

    #[test]
    fn membership_uses_resolved_ids_across_renames_and_moves() -> testresult::TestResult {
        let initial = postgres(
            "CREATE TABLESPACE first LOCATION '/catalog-fixture';
             CREATE TABLESPACE second LOCATION '/catalog-fixture';
             SET default_tablespace = 'first';
             CREATE TABLE t (n int);
             CREATE MATERIALIZED VIEW v AS SELECT 1 AS n;
             ALTER TABLESPACE first RENAME TO archive;",
        )?
        .freeze();
        let archive = initial
            .tablespace("archive")
            .expect("renamed tablespace")
            .id();
        let second = initial.tablespace("second").expect("destination").id();
        let table = initial
            .get_table_impl(&FullName::with_schema("public", "t"))
            .expect("table");
        assert_eq!(
            initial.relation_tablespace(&DependencyIdentity::Table(table.id())),
            Some(archive)
        );
        assert_eq!(
            initial
                .direct_dependents(&DependencyIdentity::Tablespace(archive))
                .len(),
            2
        );

        let moved = apply(
            schema_creation_child(initial.clone()),
            "ALTER MATERIALIZED VIEW ALL IN TABLESPACE archive SET TABLESPACE second;
             ALTER TABLE t SET TABLESPACE second;
             DROP TABLESPACE archive;",
        )?
        .freeze();
        assert!(moved.tablespace("archive").is_none());
        assert_eq!(
            moved.relation_tablespace(&DependencyIdentity::Table(table.id())),
            Some(second)
        );
        assert_eq!(
            moved
                .direct_dependents(&DependencyIdentity::Tablespace(second))
                .len(),
            2
        );
        assert_eq!(
            initial
                .direct_dependents(&DependencyIdentity::Tablespace(archive))
                .len(),
            2
        );
        Ok(())
    }
}
