//! Track relation tablespaces in the dependency graph.

use crate::{
    ast::ObjectKind,
    catalog_objects::TablespaceId,
    context::{
        TablespaceInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{AnalysisError, OwnedObjectDefinition, OwnerSpecification, OwnershipIdentity},
};
use std::sync::Arc;

#[derive(Debug)]
struct TablespaceDropBlocker;

impl CatalogDependent for TablespaceDropBlocker {
    fn remove(
        &self,
        _context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        AnalysisError::raise_unexpected_input("a tablespace dependency cannot remove its member")
    }

    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        false
    }
}

impl SchemaFileContext {
    pub(super) fn change_tablespace_owner(&mut self, name: &str, owner: &OwnerSpecification) {
        let source = self.inner.catalog.source.clone();
        self.inner
            .catalog
            .tablespaces
            .change_owner(name, owner, source);
    }
}

impl SchemaCatalog {
    pub(super) fn tablespace_ownership(&self, name: &FullName) -> Vec<OwnedObjectDefinition> {
        let Some(space) = self.tablespace(name.name().as_str()) else {
            return Vec::new();
        };
        let identity = OwnershipIdentity::named(ObjectKind::TABLESPACE, name);
        vec![OwnedObjectDefinition::new(&identity, space.owner())]
    }

    pub(super) fn register_relation_tablespace(
        &mut self,
        member: DependencyIdentity,
        tablespace: TablespaceId,
    ) {
        let destination = DependencyIdentity::Tablespace(tablespace);
        self.register_dependency(
            destination,
            DependencyRegistration::new(
                member,
                DependencyKind::Tablespace,
                Arc::new(TablespaceDropBlocker),
            ),
        );
    }
    pub(super) fn sync_relation_tablespace(
        &mut self,
        member: DependencyIdentity,
        previous: Option<TablespaceId>,
        current: Option<TablespaceId>,
    ) {
        if previous == current {
            return;
        }
        if let Some(previous) = previous {
            self.unregister_dependency(&DependencyIdentity::Tablespace(previous), &member);
        }
        if let Some(current) = current {
            self.register_relation_tablespace(member, current);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            ParseContext, TableInfoRead, TablespaceInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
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
        assert_eq!(table.resolved_tablespace(), Some(archive));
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
            moved
                .get_table_by_id(table.id())
                .unwrap()
                .1
                .resolved_tablespace(),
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

#[cfg(test)]
mod tablespace_tests {
    use crate::{
        catalog_objects::TablespaceId,
        context::{
            ParseContext, TableInfoRead, TablespaceInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        test_helpers::{apply, heavy::postgres_root, name, postgres, schema_creation_child},
    };

    #[test]
    fn moving_partitioned_parent_changes_only_future_partitions() -> testresult::TestResult {
        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "CREATE TABLESPACE archive LOCATION '/analysis/archive';
             CREATE TABLE parent (id integer) PARTITION BY RANGE (id);
             CREATE TABLE early PARTITION OF parent FOR VALUES FROM (0) TO (1);
             ALTER TABLE parent SET TABLESPACE archive;
             CREATE TABLE middle PARTITION OF parent FOR VALUES FROM (1) TO (2);",
        )?
        .freeze();
        let archive = context.tablespace("archive").unwrap().id();
        let context = apply(
            schema_creation_child(context),
            "ALTER TABLE parent SET TABLESPACE pg_default;
             CREATE TABLE late PARTITION OF parent FOR VALUES FROM (2) TO (3);",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        for (table, expected) in [
            ("parent", TablespaceId::PG_DEFAULT),
            ("early", TablespaceId::PG_DEFAULT),
            ("middle", archive),
            ("late", TablespaceId::PG_DEFAULT),
        ] {
            let definition = context.get_table_impl(&name(table)).unwrap();
            assert_eq!(definition.resolved_tablespace(), Some(expected), "{table}");
        }
        Ok(())
    }

    #[test]
    fn invalid_implicit_index_tablespace_rejects_entire_table() -> testresult::TestResult {
        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "SET default_tablespace = 'pg_global';
             CREATE TABLE allowed (id integer) TABLESPACE pg_default;
             CREATE TABLE rejected (id integer PRIMARY KEY) TABLESPACE pg_default;",
        )?;
        assert!(context.get_table_impl(&name("allowed")).is_some());
        assert!(context.get_table_impl(&name("rejected")).is_none());
        assert!(
            context
                .problems()
                .iter()
                .any(|problem| problem.code() == "tablespace")
        );
        Ok(())
    }

    #[test]
    fn alter_validates_implicit_index_tablespace_before_publication() -> testresult::TestResult {
        use crate::context::IndexInfoRead;

        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "CREATE TABLE t (id integer);
             SET default_tablespace = 'pg_global';
             ALTER TABLE t ADD CONSTRAINT bad_key UNIQUE (id);",
        )?;
        assert!(context.get_index_impl(&name("bad_key")).is_none());
        let table = context.get_table_impl(&name("t")).unwrap();
        assert!(table.alter_statements().is_empty());
        assert!(
            context
                .problems()
                .iter()
                .any(|problem| problem.code() == "tablespace")
        );
        Ok(())
    }

    #[test]
    fn invalid_generated_partition_index_tablespace_rejects_creation_and_attachment()
    -> testresult::TestResult {
        use crate::context::{IndexInfoRead, dependency::DependencyIdentity};

        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "CREATE TABLE parent (id integer) PARTITION BY RANGE (id);
             CREATE INDEX parent_idx ON parent (id);
             CREATE TABLE standalone (id integer);
             SET default_tablespace = 'pg_global';
             CREATE TABLE failed PARTITION OF parent FOR VALUES FROM (0) TO (10)
               TABLESPACE pg_default;
             ALTER TABLE parent ATTACH PARTITION standalone FOR VALUES FROM (0) TO (10);",
        )?;
        let parent = context.get_table_impl(&name("parent")).unwrap();
        let standalone = context.get_table_impl(&name("standalone")).unwrap();
        let parent_id = DependencyIdentity::Table(parent.id());
        let child_id = standalone.id();
        assert_eq!(
            context
                .problems()
                .iter()
                .filter(|problem| problem.code() == "tablespace")
                .count(),
            2
        );
        assert!(context.get_table_impl(&name("failed")).is_none());
        assert!(context.partition_children(&parent_id).is_empty());
        assert!(context.indexes_for_table_id(child_id).is_empty());

        let attached = apply(
            context,
            "RESET default_tablespace;
             ALTER TABLE parent ATTACH PARTITION standalone FOR VALUES FROM (0) TO (10);",
        )?;
        assert_eq!(
            attached.partition_children(&parent_id),
            &[DependencyIdentity::Table(child_id)]
        );
        let indexes = attached.indexes_for_table_id(child_id);
        assert_eq!(indexes.len(), 1);
        assert_eq!(
            indexes[0].resolved_tablespace(),
            Some(TablespaceId::PG_DEFAULT)
        );
        let nested = apply(
            attached,
            "CREATE TABLE middle (id integer) PARTITION BY RANGE (id);
             CREATE TABLE leaf PARTITION OF middle FOR VALUES FROM (10) TO (20);
             ALTER TABLE parent ATTACH PARTITION middle FOR VALUES FROM (10) TO (20);",
        )?;
        let middle = nested.get_table_impl(&name("middle")).unwrap();
        let leaf = nested.get_table_impl(&name("leaf")).unwrap();
        let middle_indexes = nested.indexes_for_table_id(middle.id());
        let leaf_indexes = nested.indexes_for_table_id(leaf.id());
        assert_eq!(middle_indexes.len(), 1);
        assert_eq!(leaf_indexes.len(), 1);
        assert_eq!(
            leaf_indexes[0].partition_parent(),
            Some(&middle_indexes[0].id())
        );
        assert_eq!(
            leaf_indexes[0].resolved_tablespace(),
            Some(TablespaceId::PG_DEFAULT)
        );
        Ok(())
    }

    #[test]
    fn index_rename_keeps_explicit_and_implicit_tablespaces() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let context = postgres(
            "CREATE TABLESPACE archive LOCATION '/analysis/archive';
             CREATE TABLE t (id integer);
             CREATE INDEX explicit_index ON t (id) TABLESPACE archive;
             CREATE INDEX implicit_index ON t (id);
             ALTER TABLESPACE archive RENAME TO renamed_archive;
             SET default_tablespace = 'renamed_archive';
             ALTER INDEX explicit_index RENAME TO renamed_explicit;
             ALTER INDEX implicit_index RENAME TO renamed_implicit;",
        )?;
        let archive = context.tablespace("renamed_archive").unwrap().id();
        for (index, expected) in [
            ("renamed_explicit", archive),
            ("renamed_implicit", TablespaceId::PG_DEFAULT),
        ] {
            let definition = context.get_index_impl(&name(index)).unwrap();
            assert_eq!(definition.resolved_tablespace(), Some(expected), "{index}");
        }
        assert!(context.problems().is_empty());
        Ok(())
    }

    #[test]
    fn index_moves_update_membership_and_preserve_parent_layer() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let parent = postgres(
            "CREATE TABLESPACE source_space LOCATION '/catalog-fixture';
             CREATE TABLESPACE destination_space LOCATION '/catalog-fixture';
             CREATE TABLE t (id int);
             CREATE INDEX ix ON t (id) TABLESPACE source_space;",
        )?
        .freeze();
        let source = parent.tablespace("source_space").unwrap().id();
        let destination = parent.tablespace("destination_space").unwrap().id();
        let child = apply(
            schema_creation_child(parent.clone()),
            "ALTER INDEX ix SET TABLESPACE destination_space;
             ALTER INDEX ix SET (fillfactor = 75);
             ALTER INDEX ix RENAME TO moved_ix;",
        )?;
        let index = child.get_index_impl(&name("moved_ix")).unwrap();
        assert_eq!(index.resolved_tablespace(), Some(destination));
        assert_eq!(
            parent
                .get_index_impl(&name("ix"))
                .unwrap()
                .resolved_tablespace(),
            Some(source)
        );
        let identity = DependencyIdentity::Index(index.id());
        assert!(
            child
                .direct_dependencies(&identity)
                .iter()
                .any(|edge| edge.target() == &DependencyIdentity::Tablespace(destination))
        );
        assert!(
            !child
                .direct_dependencies(&identity)
                .iter()
                .any(|edge| edge.target() == &DependencyIdentity::Tablespace(source))
        );
        assert!(child.problems().is_empty());
        Ok(())
    }

    #[test]
    fn bulk_index_move_selects_current_members_and_is_atomic() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let initial = postgres(
            "CREATE TABLESPACE source_space LOCATION '/catalog-fixture';
             CREATE TABLESPACE destination_space LOCATION '/catalog-fixture';
             CREATE TABLE t (id int);
             CREATE INDEX ix1 ON t (id) TABLESPACE source_space;
             CREATE INDEX ix2 ON t (id) TABLESPACE source_space;
             CREATE INDEX other_ix ON t (id);",
        )?
        .freeze();
        let destination = initial.tablespace("destination_space").unwrap().id();
        let moved = apply(
            schema_creation_child(initial),
            "ALTER INDEX ALL IN TABLESPACE source_space SET TABLESPACE destination_space NOWAIT;",
        )?;
        for index in ["ix1", "ix2"] {
            assert_eq!(
                moved
                    .get_index_impl(&name(index))
                    .unwrap()
                    .resolved_tablespace(),
                Some(destination)
            );
        }
        assert_eq!(
            moved
                .get_index_impl(&name("other_ix"))
                .unwrap()
                .resolved_tablespace(),
            Some(TablespaceId::PG_DEFAULT)
        );
        assert!(moved.problems().is_empty());
        let parent = moved.freeze();
        let rejected = apply(
            schema_creation_child(parent),
            "ALTER INDEX ALL IN TABLESPACE destination_space SET TABLESPACE absent_space;",
        )?;
        for index in ["ix1", "ix2"] {
            assert_eq!(
                rejected
                    .get_index_impl(&name(index))
                    .unwrap()
                    .resolved_tablespace(),
                Some(destination)
            );
        }
        assert!(!rejected.problems().is_empty());
        Ok(())
    }

    #[test]
    fn bulk_index_owner_filter_uses_owning_table() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let context = postgres(
            "CREATE TABLESPACE source_space LOCATION '/catalog-fixture';
             CREATE TABLESPACE destination_space LOCATION '/catalog-fixture';
             CREATE TABLE first_table (id int);
             CREATE TABLE second_table (id int);
             CREATE INDEX first_ix ON first_table (id) TABLESPACE source_space;
             CREATE INDEX second_ix ON second_table (id) TABLESPACE source_space;
             ALTER TABLE first_table OWNER TO alice;
             ALTER TABLE second_table OWNER TO bob;
             ALTER INDEX ALL IN TABLESPACE source_space OWNED BY alice SET TABLESPACE destination_space;",
        )?;
        let source = context.tablespace("source_space").unwrap().id();
        let destination = context.tablespace("destination_space").unwrap().id();
        assert_eq!(
            context
                .get_index_impl(&name("first_ix"))
                .unwrap()
                .resolved_tablespace(),
            Some(destination)
        );
        assert_eq!(
            context
                .get_index_impl(&name("second_ix"))
                .unwrap()
                .resolved_tablespace(),
            Some(source)
        );
        assert!(context.problems().is_empty());
        Ok(())
    }

    #[test]
    fn moved_partitioned_index_sets_future_partition_placement() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "CREATE TABLESPACE archive LOCATION '/catalog-fixture';
             CREATE TABLE parent (id integer) PARTITION BY RANGE (id);
             CREATE INDEX parent_ix ON parent (id);
             CREATE TABLE early PARTITION OF parent FOR VALUES FROM (0) TO (10);
             ALTER INDEX parent_ix SET TABLESPACE archive;
             CREATE TABLE late PARTITION OF parent FOR VALUES FROM (10) TO (20);",
        )?;
        let archive = context.tablespace("archive").unwrap().id();
        for (table, expected) in [("early", TablespaceId::PG_DEFAULT), ("late", archive)] {
            let table = context.get_table_impl(&name(table)).unwrap();
            let indexes = context.indexes_for_table_id(table.id());
            assert_eq!(indexes.len(), 1);
            assert_eq!(indexes[0].resolved_tablespace(), Some(expected));
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        Ok(())
    }

    #[test]
    fn bulk_move_includes_partitioned_and_constraint_indexes() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "CREATE TABLESPACE archive LOCATION '/catalog-fixture';
             CREATE TABLE parent (id integer PRIMARY KEY) PARTITION BY RANGE (id);
             CREATE TABLE leaf PARTITION OF parent FOR VALUES FROM (0) TO (10);
             ALTER INDEX ALL IN TABLESPACE pg_default SET TABLESPACE archive;",
        )?;
        let archive = context.tablespace("archive").unwrap().id();
        for table in ["parent", "leaf"] {
            let table = context.get_table_impl(&name(table)).unwrap();
            let indexes = context.indexes_for_table_id(table.id());
            assert_eq!(indexes.len(), 1);
            assert_eq!(indexes[0].resolved_tablespace(), Some(archive));
            assert_eq!(table.resolved_tablespace(), Some(TablespaceId::PG_DEFAULT));
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        Ok(())
    }

    #[test]
    fn unknown_bulk_index_owner_rejects_the_entire_move() -> testresult::TestResult {
        use crate::{context::IndexInfoRead, test_helpers::apply_ownership_sql};
        let context = postgres(
            "CREATE TABLESPACE source_space LOCATION '/catalog-fixture';
             CREATE TABLESPACE destination_space LOCATION '/catalog-fixture';
             CREATE TABLE known_table (id int);
             CREATE TABLE unknown_table (id int);
             CREATE INDEX known_ix ON known_table (id) TABLESPACE source_space;
             CREATE INDEX unknown_ix ON unknown_table (id) TABLESPACE source_space;
             ALTER TABLE known_table OWNER TO alice;",
        )?;
        let result = apply_ownership_sql(
            context,
            "ALTER INDEX ALL IN TABLESPACE source_space OWNED BY alice SET TABLESPACE destination_space",
        )?;
        let statement = result.ast().as_alter_index().unwrap();
        assert!(!statement.is_applicable());
        assert_eq!(
            statement.bulk().unwrap().indeterminate_owner(),
            Some(&name("unknown_ix"))
        );
        let context = result.into_context();
        let source = context.tablespace("source_space").unwrap().id();
        for index in ["known_ix", "unknown_ix"] {
            assert_eq!(
                context
                    .get_index_impl(&name(index))
                    .unwrap()
                    .resolved_tablespace(),
                Some(source)
            );
        }
        assert!(!context.problems().is_empty());
        Ok(())
    }

    #[test]
    fn duplicate_index_tablespace_commands_do_not_change_placement() -> testresult::TestResult {
        use crate::context::IndexInfoRead;
        let context = postgres(
            "CREATE TABLESPACE archive LOCATION '/catalog-fixture';
             CREATE TABLE t (id int);
             CREATE INDEX ix ON t (id);
             ALTER INDEX ix SET TABLESPACE archive, SET TABLESPACE pg_default;",
        )?;
        assert_eq!(
            context
                .get_index_impl(&name("ix"))
                .unwrap()
                .resolved_tablespace(),
            Some(TablespaceId::PG_DEFAULT)
        );
        assert!(!context.problems().is_empty());
        Ok(())
    }
}
