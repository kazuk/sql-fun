use crate::{
    names::{FullName, TableName},
    sem::{CreateIndex, IndexId, TableId, ViewId},
};

/// get index definition
pub trait IndexInfoRead {
    /// Enumerate indexes belonging to the qualified destination table.
    fn indexes_for_table(&self, table: &TableName) -> Vec<&CreateIndex> {
        self.indexes_for_relation(table.full_name())
            .into_iter()
            .filter(|index| index.target().view_id().is_none())
            .collect()
    }

    /// Enumerate indexes bound to a qualified relation.
    fn indexes_for_relation(&self, relation: &FullName) -> Vec<&CreateIndex>;

    /// Indexes bound to the exact table in this catalog lineage.
    fn indexes_for_table_id(&self, _table: TableId) -> Vec<&CreateIndex> {
        Vec::new()
    }

    /// Indexes bound to the exact view in this catalog lineage.
    fn indexes_for_view(&self, _view: ViewId) -> Vec<&CreateIndex> {
        Vec::new()
    }

    /// Find the effective index owned by this exact table constraint.
    fn index_for_constraint(&self, table: &FullName, constraint: &str) -> Option<&CreateIndex> {
        self.indexes_for_relation(table)
            .into_iter()
            .find(|index| index.owning_constraint() == Some(constraint))
    }

    /// Resolve an index ID to its visible qualified catalog key.
    fn index_name_by_id(&self, _id: IndexId) -> Option<&FullName> {
        None
    }

    /// Find the effective definition of this exact declaration.
    fn get_index_by_id(&self, _id: IndexId) -> Option<&CreateIndex> {
        None
    }

    /// Read an index by its exact qualified identity, without search-path expansion.
    fn get_index_impl(&self, index_name: &FullName) -> Option<&CreateIndex>;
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
