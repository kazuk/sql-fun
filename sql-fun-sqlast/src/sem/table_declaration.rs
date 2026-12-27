use crate::{
    ast::Dialect,
    catalog_objects::Table,
    context::{GetSourcePathWithSpan, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnCollection, CreateIndex, CreateTable,
        GeneratedSequenceView, Relation, SourcePathWithSpan, TableConstraintView, TableId,
        TablespaceReference,
    },
};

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

    const fn constraints(self) -> TableConstraintView<'a> {
        match self {
            Self::Create(table) => table.constraint_view(),
            Self::Alter(table) => table.constraint_view(),
        }
    }

    fn source(self) -> &'a SourcePathWithSpan {
        match self {
            Self::Create(table) => table.get_source_path_with_span(),
            Self::Alter(table) => table.get_source_path_with_span(),
        }
    }

    fn generated_sequences(self) -> GeneratedSequenceView<'a> {
        match self {
            Self::Create(table) => table.sequence_view(),
            Self::Alter(table) => table.sequence_view(),
        }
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
        self.constraints()
            .primary_key_columns()
            .unwrap_or_else(|| self.declared_columns().inline_primary_key_columns())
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
            .matching_temporal_key(columns, primary_only)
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
        self.constraints().declared_indexes(name, self.id())
    }

    pub(crate) fn permits_generated_sequence_creation(
        self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
    ) -> Result<bool, AnalysisError> {
        self.generated_sequences().permits_creation(
            context,
            indexes,
            self.name(),
            self.temporary(),
            self.source(),
        )
    }

    pub(crate) fn retained_primary_key_identity(self) -> Option<&'a str> {
        self.constraints().retained_primary_key_identity()
    }
}
