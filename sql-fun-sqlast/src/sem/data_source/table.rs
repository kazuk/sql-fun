use crate::{
    context::ParseContext,
    names::{AliasName, ColumnName, FullName, TableName},
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, CreateTable, DataSource, Nullable,
        SemScalarExpr, TableId, WildcardTypedRecord,
        data_source::{QualifiedSource, qualified::relation_matches},
        scalar_expr::{ColumnReferenceExpr, SystemColumnRef},
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TableDataSource {
    #[serde(skip)]
    id: Option<TableId>,
    alias: AliasSpec,
}

impl TableDataSource {
    pub(super) fn qualified_source<'a>(
        &'a self,
        source: &'a DataSource,
        context: &impl ParseContext,
        name: &FullName,
        alias: Option<&'a AliasSpec>,
    ) -> Option<QualifiedSource<'a>> {
        let alias = alias.unwrap_or(&self.alias);
        if relation_matches(context, name, self.name(context)?, alias) {
            Some(QualifiedSource::new(source, alias.name()))
        } else {
            None
        }
    }

    pub(super) fn new_data_source(id: TableId, alias: &AliasSpec) -> DataSource {
        DataSource::Table(Self {
            id: Some(id),
            alias: alias.clone(),
        })
    }

    pub(super) fn push_alias_names(&self, names: &mut Vec<AliasSpec>) {
        names.push(self.alias.clone());
    }

    pub(super) fn resolve_alias<'a>(
        &self,
        data_source: &'a DataSource,
        name: &AliasName,
    ) -> Option<(&'a DataSource, Nullable)> {
        if self.alias.name() == name {
            Some((data_source, false))
        } else {
            None
        }
    }

    pub(super) fn get_aliases_for_column<TParseContext>(
        &self,
        column: &ColumnName,
        context: &TParseContext,
        names: &mut Vec<AliasSpec>,
    ) where
        TParseContext: ParseContext,
    {
        if let Some(table) = self.definition(context)
            && (self
                .alias
                .derived_column_index(column)
                .is_some_and(|index| table.get_column_at(index).is_some())
                || table
                    .get_column_def_with_skip_count(column, self.alias.len_derived_column())
                    .is_some()
                || SystemColumnRef::lookup_type(context, column).is_some())
        {
            names.push(self.alias.clone());
        }
    }

    pub const fn table_id(&self) -> Option<TableId> {
        self.id
    }

    pub(crate) fn name<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        Some(context.get_table_by_id(self.id?)?.0)
    }

    fn definition<'a>(&self, context: &'a impl ParseContext) -> Option<&'a CreateTable> {
        Some(context.get_table_by_id(self.id?)?.1)
    }

    pub(super) fn create_column_ref<TParseContext>(
        &self,
        context: &mut TParseContext,
        alias: &AliasName,
        column: &ColumnName,
        nullability: Nullable,
    ) -> Result<ColumnReferenceExpr, AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let Some(id) = self.id else {
            return AnalysisError::raise_unexpected_none("bound table");
        };
        let Some((name, table)) = context.get_table_by_id(id) else {
            return AnalysisError::raise_unexpected_none("bound table");
        };
        let name = TableName::from(name.clone());

        let column_def = if let Some(index) = self.alias.derived_column_index(column) {
            if let Some(column_def) = table.get_column_at(index) {
                Some(column_def)
            } else {
                context.report_analysis_problem(
                    AnalysisProblem::table_not_have_column_for_derived_column_name(),
                )?;
                None
            }
        } else if let Some(column_def) =
            table.get_column_def_with_skip_count(column, self.alias.len_derived_column())
        {
            Some(column_def)
        } else if let Some(column_type) = SystemColumnRef::lookup_type(context, column) {
            return Ok(ColumnReferenceExpr::system_column(
                alias,
                column,
                id,
                &column_type,
                nullability,
            ));
        } else {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                &name, column,
            ))?;
            None
        };
        Ok(
            ColumnReferenceExpr::table_column(alias, column, id, column_def, nullability)
                .with_derived_column_name(self.alias.derived_column_index(column).is_some()),
        )
    }
}

#[cfg(test)]
mod tests;

impl TableDataSource {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.id {
            visitor.table_source(id, &self.alias);
        }
        visitor.relation(None, self.alias.name().as_str(), &[]);
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(id) = self.id {
            visitor.schema_table(id)?;
            visitor.table_source(id, &self.alias);
        }
        visitor.relation(None, self.alias.name().as_str(), &[]);
        Ok(())
    }
}

impl TableDataSource {
    pub(super) fn typed_projection_record(
        &self,
        alias: &AliasName,
        context: &impl ParseContext,
        index: usize,
    ) -> Option<WildcardTypedRecord> {
        let (name, table) = context.get_table_by_id(self.id?)?;
        let column = table.get_column_at(index)?.name().as_ref()?;
        Some(WildcardTypedRecord::new(alias, name, column))
    }

    pub(super) fn unaliased_projection_relation<'a>(
        &self,
        context: &'a impl ParseContext,
        alias: &AliasName,
    ) -> Option<&'a FullName> {
        if !self.alias.is_explicit() && self.alias.name() == alias {
            self.name(context)
        } else {
            None
        }
    }

    pub(super) fn bind_projection_ordinal(
        &self,
        context: &mut impl ParseContext,
        alias: &AliasName,
        column: &ColumnName,
        index: usize,
        nullable: bool,
    ) -> SemScalarExpr {
        let Some(table) = self.definition(context) else {
            return SemScalarExpr::column_reference(ColumnReferenceExpr::UndefinedColumn(
                column.clone(),
            ));
        };
        let definition = table.get_column_at(index);
        SemScalarExpr::column_reference(
            ColumnReferenceExpr::table_column(
                alias,
                column,
                self.id.expect("resolved table definition"),
                definition,
                nullable,
            )
            .with_derived_column_name(index < self.alias.len_derived_column()),
        )
    }
}

impl TableDataSource {
    pub(super) fn projection_column_names(
        &self,
        context: &impl ParseContext,
    ) -> Result<Vec<ColumnName>, AnalysisError> {
        let Some(table) = self.definition(context) else {
            return AnalysisError::raise_unexpected_input("star relation missing");
        };
        Ok(table.column_names())
    }
}
