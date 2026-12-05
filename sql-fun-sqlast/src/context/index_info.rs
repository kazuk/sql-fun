use crate::{
    names::{FullName, TableName},
    sem::CreateIndex,
};

/// get index definition
pub trait IndexInfoRead {
    /// Enumerate indexes belonging to the qualified destination table.
    fn indexes_for_table(&self, table: &TableName) -> Vec<&CreateIndex> {
        self.indexes_for_relation(table.full_name())
            .into_iter()
            .filter(|index| index.belongs_to(table))
            .collect()
    }

    /// Enumerate indexes bound to a qualified relation.
    fn indexes_for_relation(&self, relation: &FullName) -> Vec<&CreateIndex>;

    /// Read an index by its exact qualified identity, without search-path expansion.
    fn get_index_impl(&self, index_name: &FullName) -> Option<&CreateIndex>;
}
