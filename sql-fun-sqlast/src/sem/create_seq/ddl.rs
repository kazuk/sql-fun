//! Analysis owned by the semantic definitions in this module.

use crate::{
    AstAndContextPair,
    ast::{
        Expr as AstExpr, Literal as AstLiteral, Name as AstName, Sequence as AstSequence,
        SyntaxOption as AstSyntaxOption, SyntaxValue as AstSyntaxValue,
    },
    context::ParseContext,
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CreateSequence, OwnerSpecification, SemAst,
        create_seq::SequenceOwnership, create_seq::SequenceOwningColumn,
    },
};

impl CreateSequence {
    pub(crate) fn owned_column_from_ast_option(
        ast: &AstSyntaxOption,
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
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
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        match ast {
            AstExpr::List(parts) => Self::owned_column_from_ast_parts(parts),
            AstExpr::Column(name) => Self::owned_column_from_ast_name(name),
            AstExpr::Literal(literal) => Self::owned_column_from_ast_literal(literal),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identity"),
        }
    }

    pub(crate) fn owned_column_from_ast_parts(
        parts: &[AstExpr],
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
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
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        if ast.parts().len() == 1 && ast.parts()[0].eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        let Some((column, table)) = ast.parts().split_last() else {
            return AnalysisError::raise_unexpected_input("sequence OWNED BY column");
        };
        Ok(Some(SequenceOwningColumn {
            table: TableName::from(FullName::from_ast_name(&AstName::from_parts(table))?),
            column: ColumnName::from(column.as_str()),
        }))
    }

    pub(crate) fn owned_column_from_ast_literal(
        ast: &AstLiteral,
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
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

impl SequenceOwningColumn {
    pub(crate) fn resolve(
        self,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let Some(table) = context.resolve_table_name(&self.table) else {
            context.report_analysis_problem(AnalysisProblem::table_not_found(&self.table))?;
            return Ok(None);
        };
        if !context
            .get_table_impl(table.full_name())
            .is_some_and(|definition| definition.has_column(&self.column))
        {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                &table,
                &self.column,
            ))?;
            return Ok(None);
        }
        Ok(Some(Self {
            table,
            column: self.column,
        }))
    }

    pub(crate) fn permits_sequence(
        &self,
        context: &mut impl ParseContext,
        sequence: &FullName,
        owner: Option<&OwnerSpecification>,
    ) -> Result<bool, AnalysisError> {
        let relation = self.table.full_name();
        let same_schema =
            sequence.catalog() == relation.catalog() && sequence.schema() == relation.schema();
        let different_owners = if let Some(sequence_owner) = owner
            && let Some(sequence_role) = sequence_owner.name()
            && let Some(table) = context.get_table_impl(relation)
            && let Some(table_owner) = table.owner()
            && let Some(table_role) = table_owner.name()
        {
            sequence_role != table_role
        } else {
            false
        };
        if same_schema && !different_owners {
            return Ok(true);
        }
        context.report_analysis_problem(AnalysisProblem::SequenceOwnershipMismatch)?;
        Ok(false)
    }
}

impl CreateSequence {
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
            let Some(column) = Self::owned_column_from_ast_option(option)? else {
                continue;
            };
            let Some(owning) = column.resolve(&mut context)? else {
                sequence.rejected = true;
                continue;
            };
            let key = context.creation_name(&name, ast.temporary())?;
            if owning.permits_sequence(&mut context, &key, sequence.owner())? {
                sequence.owned_by = Some(SequenceOwnership::Column(owning));
            } else {
                sequence.rejected = true;
            }
        }
        let context = if sequence.can_apply() {
            context.apply_create_sequence(&sequence)?
        } else {
            context
        };
        Ok(AstAndContextPair::new(
            SemAst::from_create_sequence(&sequence),
            context,
        ))
    }
}

#[cfg(test)]
mod owning_column_tests {
    use crate::{
        context::SequenceInfoRead,
        names::FullName,
        sem::SemAst,
        test_helpers::{ownership::apply_ownership_sql, serial},
    };

    #[test]
    fn create_retains_rejected_ownership_in_semantic_result() -> testresult::TestResult {
        let context = serial::context();
        let context = apply_ownership_sql(context, "CREATE SCHEMA other")?.into_context();
        let context =
            apply_ownership_sql(context, "CREATE TABLE items (id integer)")?.into_context();
        let (statement, context) = apply_ownership_sql(
            context,
            "CREATE SEQUENCE other.counter OWNED BY public.items.id",
        )?
        .into_parts();
        let SemAst::CreateSequence(sequence) = statement else {
            panic!("expected analyzed CREATE SEQUENCE");
        };

        assert!(!sequence.can_apply());
        assert_eq!(context.problems()[0].code(), "sequence_ownership_mismatch");
        assert!(
            context
                .get_sequence_impl(&FullName::with_schema("other", "counter"))
                .is_none()
        );
        Ok(())
    }
}
