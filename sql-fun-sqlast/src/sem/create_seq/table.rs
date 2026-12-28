use crate::{
    catalog_objects::Sequence,
    context::{ParseContext, SequenceInfoRead},
    names::TableName,
    sem::{
        AnalysisError, AnalysisProblem, CreateIndex, CreateSequence, GeneratedSequence, Kind,
        SourcePathWithSpan, problem::CreationProblem,
    },
};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(crate) struct GeneratedSequenceView<'a>(&'a [GeneratedSequence]);

impl<'a> GeneratedSequenceView<'a> {
    pub(crate) const fn new(sequences: &'a [GeneratedSequence]) -> Self {
        Self(sequences)
    }

    pub(crate) fn permits_creation(
        self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
        name: &TableName,
        temporary: bool,
        source: &SourcePathWithSpan,
    ) -> Result<bool, AnalysisError> {
        let table = context.creation_name(name.full_name(), temporary)?;
        let mut names = HashSet::new();
        for sequence in self
            .0
            .iter()
            .filter_map(GeneratedSequence::staged_definition)
        {
            let conflict = if sequence.name() == &table {
                Some(Kind::table())
            } else if !names.insert(sequence.name()) {
                Some(Kind::sequence())
            } else {
                None
            };
            if let Some(kind) = conflict {
                context.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    sequence.name(),
                    Kind::sequence(),
                    kind,
                    source.span(),
                )))?;
                return Ok(false);
            }
            if !context.permits_relation_creation(
                sequence.name(),
                Kind::sequence(),
                false,
                false,
            )? {
                return Ok(false);
            }
            if CreateIndex::contains_name(indexes, sequence.name()) {
                context.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    sequence.name(),
                    Kind::index(),
                    Kind::sequence(),
                    source.span(),
                )))?;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TableGeneratedSequences(Vec<GeneratedSequence>);

impl TableGeneratedSequences {
    pub(crate) fn from_definitions(sequences: &[GeneratedSequence]) -> Self {
        Self(sequences.to_vec())
    }

    pub(crate) fn view(&self) -> GeneratedSequenceView<'_> {
        GeneratedSequenceView::new(&self.0)
    }

    pub(crate) fn apply_staged<C: ParseContext>(&self, mut context: C) -> Result<C, AnalysisError> {
        for sequence in self.staged() {
            context = context.apply_create_sequence(sequence)?;
        }
        Ok(context)
    }

    pub(crate) fn serial_sequences<'a, C: SequenceInfoRead + ?Sized>(
        &self,
        context: &'a C,
    ) -> Vec<&'a Sequence> {
        self.0
            .iter()
            .filter_map(|sequence| {
                context
                    .get_sequence_by_id(sequence.id())
                    .map(|(_, sequence)| sequence)
            })
            .filter(|sequence| !sequence.is_identity_sequence())
            .collect()
    }

    pub(crate) fn record_added(&mut self, sequences: &[CreateSequence]) {
        self.0.extend(
            sequences
                .iter()
                .map(|sequence| GeneratedSequence::published(sequence.id())),
        );
    }

    pub(crate) fn retain_staged(&mut self, sequences: &[CreateSequence]) {
        self.0 = sequences
            .iter()
            .cloned()
            .map(GeneratedSequence::staged)
            .collect();
    }

    fn staged(&self) -> impl Iterator<Item = &CreateSequence> {
        self.0
            .iter()
            .filter_map(GeneratedSequence::staged_definition)
    }

    pub(crate) fn publish(&mut self) {
        for sequence in &mut self.0 {
            sequence.publish();
        }
    }
}
