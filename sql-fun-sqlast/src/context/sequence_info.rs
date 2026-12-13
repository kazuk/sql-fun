use crate::sem::{SequenceId, TableId};
use crate::{
    names::{FullName, TableName},
    sem::{AlterSequence, AnalysisError, CreateSequence, CreateTable, DropSequence},
};

/// get sequence definition
pub trait SequenceInfoRead {
    /// Resolve a sequence identity in the effective catalog.
    fn get_sequence_by_id(&self, _id: SequenceId) -> Option<(&FullName, &CreateSequence)> {
        None
    }

    /// Exact names of sequences in the selected catalog.
    fn sequence_names(&self) -> Vec<FullName> {
        Vec::new()
    }

    /// Enumerate sequences owned by the bound table.
    fn sequences_owned_by_table(&self, _id: TableId) -> Vec<CreateSequence> {
        Vec::new()
    }

    /// Sequences dependent on the relation currently visible under this name.
    fn sequences_owned_by(&self, _table: &TableName) -> Vec<CreateSequence> {
        Vec::new()
    }

    /// Resolve a table's retained serial sequence references in table order.
    fn serial_sequences_for_table(&self, table: &CreateTable) -> Vec<&CreateSequence> {
        table
            .generated_sequence_ids()
            .filter_map(|id| {
                self.get_sequence_by_id(id)
                    .map(|(_, definition)| definition)
            })
            .filter(|definition| definition.identity_owner().is_none())
            .collect()
    }

    /// get `CREATE SEQUENCE` statement by full name
    fn get_sequence_impl(&self, key: &FullName) -> Option<&CreateSequence>;
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{BaseParseContext, ParseContext, SequenceInfoRead, SequenceInfoWrite},
        names::FullName,
        sem::CreateSequence,
        test_helpers::column_attributes as catalog,
    };

    #[test]
    fn resolves_only_visible_retained_serial_references_in_order() -> testresult::TestResult {
        let context = catalog::seed("CREATE TABLE t (id integer)", "17")?;
        let first = CreateSequence::new(&FullName::with_schema("public", "first_seq"));
        let second = CreateSequence::new(&FullName::with_schema("public", "second_seq"));
        let missing = CreateSequence::new(&FullName::with_schema("public", "missing_seq"));
        let unrelated = CreateSequence::new(&FullName::with_schema("public", "unrelated_seq"));
        let mut table = context.get_table(&catalog::table_name()).unwrap().clone();
        table.retain_generated_sequences(vec![first.clone(), missing, second.clone()]);

        let parent = context
            .apply_create_sequence(&second)?
            .apply_create_sequence(&unrelated)?
            .freeze();
        let child = catalog::child(parent.clone()).apply_create_sequence(&first)?;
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
