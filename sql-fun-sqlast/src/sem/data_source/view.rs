use crate::{
    context::ParseContext,
    names::{AliasName, ColumnName, FullName, ViewName},
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, ColumnDefinition, ColumnReferenceExpr,
        DataSource, Nullable, ResultColumn, SemScalarExpr, ViewId, ViewLike, WildcardTypedRecord,
        data_source::{QualifiedSource, qualified::relation_matches},
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewDataSource {
    #[serde(skip)]
    id: Option<ViewId>,
    alias: AliasSpec,
}

impl ViewDataSource {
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

    fn result_column<'a>(
        &self,
        view: &'a ViewLike,
        column: &ColumnName,
    ) -> Option<&'a ResultColumn> {
        let columns = view.result_columns();
        if let Some(index) = self.alias.derived_column_index(column) {
            columns.get_column_at(index)
        } else {
            columns.get_column_with_skip_count(column, self.alias.len_derived_column())
        }
    }
    fn column_definition(&self, view: &ViewLike, column: &ColumnName) -> Option<ColumnDefinition> {
        self.result_column(view, column)
            .map(ResultColumn::create_column_definition)
    }
    pub(super) fn create_column_ref(
        &self,
        context: &mut impl ParseContext,
        alias: &AliasName,
        column: &ColumnName,
        nullability: Nullable,
    ) -> Result<ColumnReferenceExpr, AnalysisError> {
        let definition = match self.definition(context) {
            Some(view) => self.column_definition(view, column),
            None => None,
        };
        if definition.is_none()
            && let Some(name) = self.name(context)
        {
            let name = ViewName::from_full_name(name);
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_view(
                &name, column,
            ))?;
        }
        Ok(ColumnReferenceExpr::view_column(
            alias,
            column,
            self.id,
            definition.as_ref(),
            nullability,
        ))
    }

    pub(super) fn new(id: ViewId, alias: &AliasSpec) -> Self {
        Self {
            id: Some(id),
            alias: alias.clone(),
        }
    }

    /// Completed catalog binding, available while analyzing in memory.
    pub const fn view_id(&self) -> Option<ViewId> {
        self.id
    }

    pub(crate) fn name<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        Some(context.get_view_by_id(self.id?)?.0)
    }

    pub(crate) fn definition<'a>(&self, context: &'a impl ParseContext) -> Option<&'a ViewLike> {
        Some(context.get_view_by_id(self.id?)?.1)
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
        if let Some(view) = self.definition(context)
            && self.result_column(view, column).is_some()
        {
            names.push(self.alias.clone());
        }
    }
}

impl ViewDataSource {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.id {
            visitor.view_binding(id, &self.alias);
        }
        visitor.relation(None, self.alias.name().as_str(), &[]);
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(id) = self.id {
            visitor.schema_view(id)?;
            visitor.view_binding(id, &self.alias);
        }
        visitor.relation(None, self.alias.name().as_str(), &[]);
        Ok(())
    }
}

impl ViewDataSource {
    pub(super) fn typed_projection_record(
        &self,
        alias: &AliasName,
        context: &impl ParseContext,
        index: usize,
    ) -> Option<WildcardTypedRecord> {
        WildcardTypedRecord::from_view(alias, self.id?, context, index)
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
        let definition = if let Some(view) = self.definition(context)
            && let Some(column) = view.result_columns().get_column_at(index)
        {
            Some(column.create_column_definition())
        } else {
            None
        };
        SemScalarExpr::column_reference(ColumnReferenceExpr::view_column(
            alias,
            column,
            self.id,
            definition.as_ref(),
            nullable,
        ))
    }
}

impl ViewDataSource {
    pub(super) fn projection_column_names(
        &self,
        context: &impl ParseContext,
    ) -> Result<Vec<ColumnName>, AnalysisError> {
        let Some(view) = self.definition(context) else {
            return AnalysisError::raise_unexpected_none("star view");
        };
        Ok(view.result_columns().names())
    }
}
