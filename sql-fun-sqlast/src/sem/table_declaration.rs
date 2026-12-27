use crate::{
    ast::Dialect,
    catalog_objects::Table,
    context::{GetSourcePathWithSpan, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnCollection, Constraint, CreateIndex, CreateSequence,
        CreateTable, GeneratedSequence, Kind, Relation, SourcePathWithSpan, TableId,
        TablespaceReference, problem::CreationProblem,
    },
};
use std::collections::{HashMap, HashSet};

/// The row available for constraint analysis during CREATE or a staged ALTER.
#[derive(Clone, Copy)]
pub(crate) enum TableDeclaration<'a> {
    Create(&'a CreateTable),
    Alter(&'a Table),
}

impl<'a> TableDeclaration<'a> {
    pub(crate) const fn from_create_table(table: &'a CreateTable) -> Self {
        Self::Create(table)
    }

    pub(crate) const fn from_catalog_table(table: &'a Table) -> Self {
        Self::Alter(table)
    }

    const fn constraints(self) -> &'a HashMap<ConstraintName, Constraint> {
        match self {
            Self::Create(table) => table.constraints(),
            Self::Alter(table) => table.constraints(),
        }
    }

    fn source(self) -> &'a SourcePathWithSpan {
        match self {
            Self::Create(table) => table.get_source_path_with_span(),
            Self::Alter(table) => table.get_source_path_with_span(),
        }
    }

    fn staged_generated_sequences(self) -> impl Iterator<Item = &'a CreateSequence> {
        let sequences = match self {
            Self::Create(table) => table.generated_sequences(),
            Self::Alter(table) => table.generated_sequences(),
        };
        sequences
            .iter()
            .filter_map(GeneratedSequence::staged_definition)
    }

    pub(crate) const fn is_partitioned(self) -> bool {
        match self {
            Self::Create(table) => table.is_partitioned(),
            Self::Alter(table) => table.is_partitioned(),
        }
    }

    pub(crate) fn relation(self) -> Option<&'a Relation> {
        match self {
            Self::Create(table) => table.relation(),
            Self::Alter(table) => table.relation(),
        }
    }

    pub(crate) const fn name(self) -> &'a TableName {
        match self {
            Self::Create(table) => table.name(),
            Self::Alter(table) => table.name(),
        }
    }

    pub(crate) const fn temporary(self) -> bool {
        match self {
            Self::Create(table) => table.temporary(),
            Self::Alter(table) => table.temporary(),
        }
    }

    pub(crate) const fn id(self) -> TableId {
        match self {
            Self::Create(table) => table.id(),
            Self::Alter(table) => table.id(),
        }
    }

    pub(crate) const fn declared_columns(self) -> &'a ColumnCollection {
        match self {
            Self::Create(table) => table.declared_columns(),
            Self::Alter(table) => table.declared_columns(),
        }
    }

    pub(crate) fn primary_key_columns(self) -> Vec<&'a ColumnName> {
        if let Some(pk) = self
            .constraints()
            .iter()
            .find_map(|(_, c)| c.as_primary_key_constraint())
        {
            pk.keys().iter().collect()
        } else {
            self.declared_columns().inline_primary_key_columns()
        }
    }

    pub(crate) fn primary_key_column_names(self) -> Vec<ColumnName> {
        self.primary_key_columns().into_iter().cloned().collect()
    }

    pub(crate) fn matching_temporal_key(
        self,
        columns: &[ColumnName],
        primary_only: bool,
    ) -> Option<&'a str> {
        self.constraints()
            .iter()
            .filter(|(_, constraint)| {
                if (primary_only && !constraint.is_primary_key_constraint())
                    || constraint.period_column().is_none()
                    || constraint.period_column() != columns.last()
                {
                    return false;
                }
                let key_columns = constraint.unique_key_columns();
                key_columns.len() == columns.len()
                    && key_columns.iter().all(|column| columns.contains(column))
            })
            .map(|(identity, _)| identity.as_str())
            .min()
    }

    pub(crate) fn resolve_reference_columns(
        self,
        context: &mut impl ParseContext,
        requested: &TableName,
        explicit: Option<&[ColumnName]>,
    ) -> Result<(Vec<ColumnName>, bool), AnalysisError> {
        let columns = if let Some(columns) = explicit {
            columns.to_vec()
        } else {
            self.primary_key_columns().into_iter().cloned().collect()
        };
        // SQLite checks parent-key validity when preparing DML, not CREATE TABLE.
        let valid = if context.dialect() == Dialect::postgres() {
            if explicit.is_none() && columns.is_empty() {
                context.report_analysis_problem(
                    AnalysisProblem::foreign_key_referenced_primary_key_missing(requested),
                )?;
                return Ok((columns, false));
            }
            self.check_reference_columns(context, requested, &columns)?
        } else {
            true
        };
        Ok((columns, valid))
    }

    pub(crate) fn check_reference_columns(
        self,
        context: &mut impl ParseContext,
        requested: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        self.declared_columns()
            .check_reference_columns(context, requested, columns)
    }
    pub(crate) fn resolve_tablespace(
        self,
        context: &mut impl ParseContext,
    ) -> Result<TablespaceReference, AnalysisError> {
        let cached = match self {
            Self::Create(table) => table.creation_tablespace(),
            Self::Alter(table) => table.creation_tablespace(),
        };
        if let Some(resolved_tablespace) = cached {
            return Ok(resolved_tablespace.clone());
        }
        let relation = self.relation();
        let inherited = if self.is_partition()
            && let Some(relation) = relation
            && let Some(DependencyIdentity::Table(parent)) = relation.parent_ids().first()
            && let Some((_, parent)) = context.get_table_by_id(*parent)
        {
            parent.resolved_tablespace()
        } else {
            None
        };
        let tablespace = if let Some(relation) = relation {
            relation.tablespace()
        } else {
            None
        };
        TablespaceReference::for_creation(
            tablespace,
            self.temporary(),
            inherited,
            self.is_partitioned(),
            context,
        )
    }

    const fn is_partition(self) -> bool {
        match self {
            Self::Create(table) => table.is_partition(),
            Self::Alter(table) => table.is_partition(),
        }
    }

    pub(crate) fn declared_indexes(
        self,
        name: &FullName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        let mut indexes = Vec::new();
        for constraint in self.constraints().values() {
            if constraint.is_index_backed() {
                for change in constraint.implicit_changes(&TableName::from(name.clone()))? {
                    indexes.push(
                        change
                            .into_index()
                            .with_table_identity(name)
                            .with_bound_table(self.id()),
                    );
                }
            }
        }
        // Constraint lookup uses a hash map. Publish in declaration order.
        indexes.sort_unstable_by_key(CreateIndex::id);
        Ok(indexes)
    }

    pub(crate) fn permits_generated_sequence_creation(
        self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
    ) -> Result<bool, AnalysisError> {
        let table = context.creation_name(self.name().full_name(), self.temporary())?;
        let mut names = HashSet::new();
        for sequence in self.staged_generated_sequences() {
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
                    self.source().span(),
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
                    self.source().span(),
                )))?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn retained_primary_key_identity(self) -> Option<&'a str> {
        self.constraints()
            .iter()
            .find(|(_, key)| key.is_primary_key_constraint())
            .map(|(identity, _)| identity.as_str())
    }
}
