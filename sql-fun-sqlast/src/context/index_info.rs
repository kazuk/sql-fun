use crate::{
    catalog_objects::Index,
    context::ObjectInfoRead,
    error::AnalysisError,
    names::{FullName, TableName},
    sem::{
        AlterIndex, CreateIndex, DropIndex, IndexId, TableId, ViewId, expand_relation_search_path,
    },
};

/// get index definition
pub trait IndexInfoRead: ObjectInfoRead {
    /// Look up an index, expanding unqualified names through the active search path.
    /// Explicitly qualified names are read directly.
    fn get_index(&self, name: &FullName) -> Option<&Index> {
        expand_relation_search_path(self, name, |key| self.get_index_impl(key))
    }

    /// Resolve a SQLite index in SQLite index search order, independently of table lookup.
    fn sqlite_maintenance_index(&self, name: &FullName) -> Option<FullName>;

    /// Whether any rebuildable catalog index references this collation.
    fn index_uses_collation(&self, collation: &FullName) -> bool;

    /// Whether the index has a custom index method.
    fn index_has_custom_method(&self, name: &FullName) -> bool;

    /// Whether the index backs an index method with a B-tree.
    fn index_is_backing_btree(&self, name: &FullName) -> bool;

    /// Enumerate indexes belonging to the qualified destination table.
    fn indexes_for_table(&self, table: &TableName) -> Vec<&Index> {
        self.indexes_for_relation(table.full_name())
            .into_iter()
            .filter(|index| index.target().view_id().is_none())
            .collect()
    }

    /// Enumerate indexes bound to a qualified relation.
    fn indexes_for_relation(&self, relation: &FullName) -> Vec<&Index>;

    /// Indexes bound to the exact table in this catalog lineage.
    fn indexes_for_table_id(&self, _table: TableId) -> Vec<&Index>;

    /// Indexes bound to the exact view in this catalog lineage.
    fn indexes_for_view(&self, _view: ViewId) -> Vec<&Index>;

    /// Find the effective index owned by this exact table constraint.
    fn index_for_constraint(&self, table: &FullName, constraint: &str) -> Option<&Index> {
        self.indexes_for_relation(table)
            .into_iter()
            .find(|index| index.owning_constraint() == Some(constraint))
    }

    /// Resolve an index ID to its visible qualified catalog key.
    fn index_name_by_id(&self, _id: IndexId) -> Option<&FullName>;

    /// Find the effective definition of this exact declaration.
    fn get_index_by_id(&self, _id: IndexId) -> Option<&Index>;

    /// Read an index by its exact qualified identity, without search-path expansion.
    fn get_index_impl(&self, index_name: &FullName) -> Option<&Index>;
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{IndexInfoRead, ParseContext},
        names::FullName,
        test_helpers,
    };

    #[test]
    fn finds_only_the_effective_constraint_owned_index() -> testresult::TestResult {
        let context = test_helpers::seed(
            "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY)",
            "17",
        )?;
        let context =
            test_helpers::column_attributes_apply(context, "CREATE INDEX ordinary ON t (id)")?
                .into_context();
        let parent = context.freeze();
        let child = test_helpers::column_attributes_child(parent.clone());
        let table = test_helpers::table_name();
        let index_name = FullName::with_schema("public", "t_key");
        assert_eq!(
            child
                .index_for_constraint(table.full_name(), "t_key")
                .unwrap()
                .name(),
            &index_name
        );
        assert!(
            child
                .index_for_constraint(table.full_name(), "ordinary")
                .is_none()
        );
        assert!(
            child
                .index_for_constraint(&FullName::with_schema("other", "t"), "t_key")
                .is_none()
        );

        let result =
            test_helpers::column_attributes_apply(child, "ALTER TABLE t DROP CONSTRAINT t_key")?;
        assert!(result.context().problems().is_empty());
        assert!(
            result
                .context()
                .index_for_constraint(table.full_name(), "t_key")
                .is_none()
        );
        assert!(
            parent
                .index_for_constraint(table.full_name(), "t_key")
                .is_some()
        );
        Ok(())
    }
}

/// Apply validated changes to this catalog component.
pub trait IndexInfoWrite: Sized {
    /// Apply a validated PostgreSQL DROP INDEX statement.
    fn apply_drop_index(self, statement: &DropIndex) -> Result<Self, AnalysisError>;
    /// Publish the recorded atomic ALTER INDEX replacement; rejected or skipped statements do nothing.
    fn apply_alter_index(self, index: &AlterIndex) -> Result<Self, AnalysisError>;
    /// apply `create index` statement to current schema
    fn apply_create_index(self, create_index: &CreateIndex) -> Result<Self, AnalysisError>;
}
