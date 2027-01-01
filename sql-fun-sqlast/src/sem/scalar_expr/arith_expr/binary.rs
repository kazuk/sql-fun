mod impl_build_binary_op;
mod impl_build_op_all;
mod impl_build_op_any;

use crate::sem::{
    ParseContext,
    scalar_expr::arith_expr::{BinaryOpCallSite, UndefinedOperatorCallSite},
};

use crate::sem::operators::BinaryCastCandidate;

use crate::{
    ast::Dialect,
    names::OperatorName,
    sem::{
        AnalysisError, AnalysisProblem, BinaryOperatorDefinition, OperatorDefinition,
        SemScalarExpr, TypeReference, scalar_expr::arith_expr::ArithExpr,
    },
};

pub(crate) struct ResolvedBinaryOperator {
    operator_def: Option<BinaryOperatorDefinition>,
    lexpr: SemScalarExpr,
    rexpr: SemScalarExpr,
}

impl ResolvedBinaryOperator {
    const fn new(
        operator_def: Option<BinaryOperatorDefinition>,
        lexpr: SemScalarExpr,
        rexpr: SemScalarExpr,
    ) -> Self {
        Self {
            operator_def,
            lexpr,
            rexpr,
        }
    }

    pub(crate) fn into_call_site_expr<'context, TParseContext>(
        self,
        context: &'context mut TParseContext,
        name: &OperatorName,
    ) -> Result<(SemScalarExpr, &'context mut TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        if let Some(operator) = self.operator_def {
            BinaryOpCallSite::from_operator_definition_resolved(
                context, name, operator, self.lexpr, self.rexpr,
            )
        } else {
            UndefinedOperatorCallSite::undefined_operator_resolved(
                context,
                name,
                Some(self.lexpr),
                Some(self.rexpr),
            )
        }
    }
}

impl ArithExpr {
    pub(super) fn binary_operand_type(
        context: &impl ParseContext,
        expr: &SemScalarExpr,
    ) -> Option<TypeReference> {
        if context.dialect() == Dialect::postgres() {
            expr.common_type_input()
        } else {
            expr.get_type()
        }
    }

    pub(crate) fn resolve_overload_binary<TParseContext>(
        context: &mut TParseContext,
        name: &OperatorName,
        operator_def: OperatorDefinition,
        mut lexpr: SemScalarExpr,
        mut rexpr: SemScalarExpr,
    ) -> Result<ResolvedBinaryOperator, AnalysisError>
    where
        TParseContext: ParseContext,
    {
        if let Some(left_type) = Self::binary_operand_type(context, &lexpr)
            && let Some(right_type) = Self::binary_operand_type(context, &rexpr)
        {
            let filtered = BinaryCastCandidate::resolve(
                context,
                name,
                &operator_def,
                &left_type,
                &right_type,
            )?;
            let [candidate] = filtered.as_slice() else {
                return Ok(ResolvedBinaryOperator::new(None, lexpr, rexpr));
            };
            // Comparison typing can wrap an unknown literal before overload selection.
            lexpr.bind_implicit_oid_alias(context)?;
            rexpr.bind_implicit_oid_alias(context)?;
            let (lexpr, rexpr) = candidate.wrap_implicit_cast(context, lexpr, rexpr)?;
            Ok(ResolvedBinaryOperator::new(
                Some(candidate.operator().clone()),
                lexpr,
                rexpr,
            ))
        } else {
            if lexpr.get_type().is_none() {
                context
                    .report_analysis_problem(AnalysisProblem::expression_type_not_known(&lexpr))?;
            }
            if rexpr.get_type().is_none() {
                context
                    .report_analysis_problem(AnalysisProblem::expression_type_not_known(&rexpr))?;
            }

            tracing::info!("argument type unknown");
            Ok(ResolvedBinaryOperator::new(None, lexpr, rexpr))
        }
    }
}
