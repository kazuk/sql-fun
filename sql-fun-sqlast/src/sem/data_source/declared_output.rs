use crate::{
    context::ParseContext,
    names::{AliasName, ColumnName},
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, ColumnDefinition, SemScalarExpr,
        scalar_expr::{ColumnReferenceExpr, SubQueryColumnRef},
    },
};

use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

/// Name and ordinal binding for sources with declared output columns.
pub(crate) struct DeclaredOutput<'a> {
    alias: &'a AliasSpec,
    columns: Vec<&'a ColumnDefinition>,
    reference: fn(SubQueryColumnRef) -> ColumnReferenceExpr,
}

impl<'a> DeclaredOutput<'a> {
    pub(super) const fn new(
        alias: &'a AliasSpec,
        columns: Vec<&'a ColumnDefinition>,
        reference: fn(SubQueryColumnRef) -> ColumnReferenceExpr,
    ) -> Self {
        Self {
            alias,
            columns,
            reference,
        }
    }

    pub(crate) fn validate_alias_width(
        alias: &AliasSpec,
        width: usize,
        problem: DocumentProblem,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if alias.len_derived_column() > width {
            context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::InvalidDocument(problem),
            ))?;
        }
        Ok(())
    }

    pub(super) fn column_names(&self) -> Vec<ColumnName> {
        self.columns
            .iter()
            .copied()
            .filter_map(|column| column.name().clone())
            .collect()
    }

    fn matching_columns(&self, name: &ColumnName) -> Vec<&ColumnDefinition> {
        self.columns
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, definition)| {
                let original = definition.name().as_ref()?;
                let visible = self.alias.derived_column_at(index).unwrap_or(original);
                if visible == name {
                    Some(definition)
                } else {
                    None
                }
            })
            .collect()
    }

    pub(super) fn alias_for_column(
        &self,
        name: &ColumnName,
    ) -> impl Iterator<Item = AliasSpec> + '_ {
        self.matching_columns(name)
            .into_iter()
            .map(|_| self.alias.clone())
    }

    pub(super) fn bind_projection_ordinal(
        &self,
        context: &mut impl ParseContext,
        alias: &AliasName,
        name: &ColumnName,
        ordinal: usize,
        nullable: bool,
    ) -> Result<SemScalarExpr, AnalysisError> {
        if let Some(definition) = self.columns.get(ordinal) {
            Ok(self.column_reference(alias, name, definition, nullable))
        } else {
            ColumnReferenceExpr::undefined_column_resolved(context, name)
        }
    }

    fn column_reference(
        &self,
        alias: &AliasName,
        name: &ColumnName,
        definition: &ColumnDefinition,
        nullable: bool,
    ) -> SemScalarExpr {
        SemScalarExpr::column_reference((self.reference)(SubQueryColumnRef::new(
            alias,
            name,
            Some(definition),
            nullable,
        )))
    }

    pub(super) fn bind_column<'context, C: ParseContext>(
        &self,
        context: &'context mut C,
        alias: &AliasName,
        name: &ColumnName,
        nullable: bool,
    ) -> Result<(SemScalarExpr, &'context mut C), AnalysisError> {
        let expression = match self.matching_columns(name).as_slice() {
            [definition] => self.column_reference(alias, name, definition, nullable),
            [] => ColumnReferenceExpr::undefined_column_resolved(context, name)?,
            _ => ColumnReferenceExpr::ambiguous_column_resolved(context, name)?,
        };
        Ok((expression, context))
    }
}
