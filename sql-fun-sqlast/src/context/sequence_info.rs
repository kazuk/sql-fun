use crate::{
    catalog_objects::{Sequence, Table},
    context::ObjectInfoRead,
    names::{FullName, TableName},
    sem::{
        AlterSequence, AnalysisError, CreateSequence, DropSequence, SequenceId, TableId,
        expand_relation_search_path,
    },
};

/// get sequence definition
pub trait SequenceInfoRead: ObjectInfoRead {
    /// get `CREATE SEQUENCE` statement by sequence name
    fn get_sequence(&self, seq_name: &FullName) -> Option<&Sequence> {
        expand_relation_search_path(self, seq_name, |key| self.get_sequence_impl(key))
    }

    /// Resolve a sequence identity in the effective catalog.
    fn get_sequence_by_id(&self, _id: SequenceId) -> Option<(&FullName, &Sequence)>;

    /// Enumerate sequences owned by the bound table.
    fn sequences_owned_by_table(&self, _id: TableId) -> Vec<Sequence>;

    /// Sequences dependent on the relation currently visible under this name.
    fn sequences_owned_by(&self, _table: &TableName) -> Vec<Sequence>;

    /// Resolve a table's retained serial sequence references in table order.
    fn serial_sequences_for_table(&self, table: &Table) -> Vec<&Sequence> {
        table.serial_sequences(self)
    }

    /// Get an installed sequence by full name.
    fn get_sequence_impl(&self, key: &FullName) -> Option<&Sequence>;
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, SequenceInfoRead, SequenceInfoWrite, TableInfoRead},
        names::FullName,
        sem::CreateSequence,
        test_helpers,
    };

    #[test]
    fn resolves_only_visible_retained_serial_references_in_order() -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t (id integer)", "17")?;
        let first = CreateSequence::new(&FullName::with_schema("public", "first_seq"));
        let second = CreateSequence::new(&FullName::with_schema("public", "second_seq"));
        let missing = CreateSequence::new(&FullName::with_schema("public", "missing_seq"));
        let unrelated = CreateSequence::new(&FullName::with_schema("public", "unrelated_seq"));
        let mut table = context
            .get_table(&test_helpers::table_name())
            .unwrap()
            .clone();
        table.retain_generated_sequences(vec![first.clone(), missing, second.clone()]);

        let parent = context
            .apply_create_sequence(&second)?
            .apply_create_sequence(&unrelated)?
            .freeze();
        let child =
            test_helpers::column_attributes_child(parent.clone()).apply_create_sequence(&first)?;
        let sequences = child.serial_sequences_for_table(&table);
        assert_eq!(
            sequences
                .iter()
                .map(|sequence| sequence.name())
                .collect::<Vec<_>>(),
            vec![first.name(), second.name()]
        );
        assert!(std::ptr::eq(
            sequences[1],
            parent.get_sequence_impl(second.name()).unwrap()
        ));
        Ok(())
    }
}

/// store and update sequence info
pub trait SequenceInfoWrite
where
    Self: Sized,
{
    /// apply `alter sequence` statement to current schema
    fn apply_alter_sequence(self, alter_seq: &AlterSequence) -> Result<Self, AnalysisError>;

    /// Apply a validated PostgreSQL sequence drop to the current schema.
    fn apply_drop_sequence(self, statement: &DropSequence) -> Result<Self, AnalysisError>;

    /// apply `create sequence` statement to current schema
    fn apply_create_sequence(self, create_sequence: &CreateSequence)
    -> Result<Self, AnalysisError>;
}
