//! Analysis owned by the semantic definitions in this module.

use crate::{
    AstAndContextPair,
    ast::{
        Expr as AstExpr, Literal as AstLiteral, Name as AstName, Sequence as AstSequence,
        SyntaxOption as AstSyntaxOption, SyntaxValue as AstSyntaxValue,
    },
    context::ParseContext,
    names::{ColumnName, FullName, TableName},
    sem::{AnalysisError, AnalysisProblem, CreateSequence, SemAst},
};

impl CreateSequence {
    pub(crate) fn owned_column_from_ast_option(
        ast: &AstSyntaxOption,
    ) -> Result<Option<(TableName, ColumnName)>, AnalysisError> {
        if ast.name() != "owned_by" {
            return Ok(None);
        }
        let Some(AstSyntaxValue::Expression(expression)) = &ast.value() else {
            return AnalysisError::raise_unexpected_input("sequence OWNED BY target");
        };
        Self::owned_column_from_ast_expression(expression)
    }

    pub(crate) fn owned_column_from_ast_expression(
        ast: &AstExpr,
    ) -> Result<Option<(TableName, ColumnName)>, AnalysisError> {
        match ast {
            AstExpr::List(parts) => Self::owned_column_from_ast_parts(parts),
            AstExpr::Column(name) => Self::owned_column_from_ast_name(name),
            AstExpr::Literal(literal) => Self::owned_column_from_ast_literal(literal),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identity"),
        }
    }

    pub(crate) fn owned_column_from_ast_parts(
        parts: &[AstExpr],
    ) -> Result<Option<(TableName, ColumnName)>, AnalysisError> {
        let mut names = Vec::new();
        for part in parts {
            names.push(Self::owned_identifier_from_ast_expression(part)?);
        }
        Self::owned_column_from_ast_name(&AstName::from_parts(&names))
    }

    pub(crate) fn owned_identifier_from_ast_expression(
        ast: &AstExpr,
    ) -> Result<String, AnalysisError> {
        match ast {
            AstExpr::Literal(literal) => Self::owned_identifier_from_ast_literal(literal),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identifier"),
        }
    }

    pub(crate) fn owned_column_from_ast_name(
        ast: &AstName,
    ) -> Result<Option<(TableName, ColumnName)>, AnalysisError> {
        if ast.parts().len() == 1 && ast.parts()[0].eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        let Some((column, table)) = ast.parts().split_last() else {
            return AnalysisError::raise_unexpected_input("sequence OWNED BY column");
        };
        Ok(Some((
            TableName::from(FullName::from_ast_name(&AstName::from_parts(table))?),
            ColumnName::from(column.as_str()),
        )))
    }

    pub(crate) fn owned_column_from_ast_literal(
        ast: &AstLiteral,
    ) -> Result<Option<(TableName, ColumnName)>, AnalysisError> {
        if let AstLiteral::Keyword(keyword) = ast
            && keyword.eq_ignore_ascii_case("none")
        {
            Ok(None)
        } else {
            AnalysisError::raise_unexpected_input("sequence OWNED BY identity")
        }
    }

    pub(crate) fn owned_identifier_from_ast_literal(
        ast: &AstLiteral,
    ) -> Result<String, AnalysisError> {
        match ast {
            AstLiteral::String(name) => Ok(name.clone()),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identifier"),
        }
    }
}

impl CreateSequence {
    pub(crate) fn resolve_owning_column(
        context: &mut impl ParseContext,
        requested: &TableName,
        column: &ColumnName,
    ) -> Result<Option<TableName>, AnalysisError> {
        let Some(table) = context.resolve_table_name(requested) else {
            context.report_analysis_problem(AnalysisProblem::table_not_found(requested))?;
            return Ok(None);
        };
        if !context
            .get_table(&table)
            .is_some_and(|definition| definition.has_column(column))
        {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                &table, column,
            ))?;
            return Ok(None);
        }
        Ok(Some(table))
    }

    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstSequence,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        let name = FullName::from_ast_name(ast.name())?;
        name.name().lint_identifier_length(&mut context)?;
        let mut sequence = Self::new(&name)
            .with_if_not_exists(ast.if_not_exists())
            .with_temporary(ast.temporary());
        sequence.set_creation_location(context.get_source_path_with_span());
        for option in ast.options() {
            if let Some((table, column)) = Self::owned_column_from_ast_option(option)? {
                if let Some(resolved) = Self::resolve_owning_column(&mut context, &table, &column)?
                {
                    sequence.bind_owner(&resolved, &column);
                } else {
                    sequence.rejected = true;
                }
            }
        }
        let context = context.apply_create_sequence(&sequence)?;
        Ok(AstAndContextPair::new(
            SemAst::from_create_sequence(&sequence),
            context,
        ))
    }
}
