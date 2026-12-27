use crate::{
    names::OperatorName,
    sem::{
        AnalysisError, OperatorDefinition, ParseContext, SemScalarExpr,
        operators::BinaryCastCandidate, scalar_expr::arith_expr::binary::ResolvedBinaryOperator,
    },
};

impl super::ArithExpr {
    /// create a instance
    pub fn build_binary_op<TParseContext>(
        mut context: TParseContext,
        name: &OperatorName,
        lexpr: SemScalarExpr,
        rexpr: SemScalarExpr,
        operator_def: OperatorDefinition,
    ) -> Result<(SemScalarExpr, TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let (value, _) =
            Self::build_binary_op_resolved(&mut context, name, lexpr, rexpr, operator_def)?;
        Ok((value, context))
    }
}

#[cfg(test)]
mod test_arith_expr_build_binary_op {
    use crate::{
        catalog_objects::Cast,
        names::{OperatorName, ValidOperatorName},
        sem::{
            BinaryOperatorDefinition, CastContext, OperatorDefinition, SemScalarExpr,
            TypeReference,
            scalar_expr::{arith_expr::ArithExpr, const_expr::ScalarConstExpr},
        },
        test_helpers::{TestParseContext, test_context},
    };

    #[rstest::rstest]
    fn test_arith_expr_build_binary_op(
        mut test_context: TestParseContext,
    ) -> ::testresult::TestResult {
        let name = OperatorName::Valid(ValidOperatorName::new("+"));
        let type_ref = TypeReference::from_master_type_name("int4");
        test_context.set_get_implicit_cast_result(
            &type_ref,
            &type_ref,
            Some(Cast::new(CastContext::NoConversion)),
        );
        let expr = SemScalarExpr::new_const(ScalarConstExpr::new_integer(10));
        let operator_def = BinaryOperatorDefinition::new(&type_ref, &type_ref, &type_ref, true);
        let operator_def = OperatorDefinition::Binary(vec![operator_def]);

        let (_expr, _context) = ArithExpr::build_binary_op(
            test_context,
            &name,
            expr.clone(),
            expr.clone(),
            operator_def,
        )?;

        Ok(())
    }
}

impl super::ArithExpr {
    pub(crate) fn build_binary_op_resolved<'context, TParseContext>(
        context: &'context mut TParseContext,
        name: &OperatorName,
        lexpr: SemScalarExpr,
        rexpr: SemScalarExpr,
        operator_def: OperatorDefinition,
    ) -> Result<(SemScalarExpr, &'context mut TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let has_string = [&lexpr, &rexpr].into_iter().any(|operand| {
            operand
                .as_const()
                .is_some_and(|value| value.as_string().is_some())
        });
        if has_string
            && let Some(left) = lexpr.common_type_input()
            && let Some(right) = rexpr.common_type_input()
            && let Some(candidate) =
                BinaryCastCandidate::resolve_with_unknown(context, &operator_def, &left, &right)
        {
            let (left, right) = candidate.wrap_implicit_cast(context, lexpr, rexpr)?;
            return ResolvedBinaryOperator::new(Some(candidate.operator().clone()), left, right)
                .into_call_site_expr(context, name);
        }
        // After an exact miss, retain domain literal coercion for mixed signatures.
        let has_domain = [&lexpr, &rexpr].into_iter().any(|operand| {
            operand
                .get_type()
                .is_some_and(|ty| ty.domain_base_type(context).is_some_and(|base| base != ty))
        });
        let (lexpr, rexpr) = if has_domain {
            SemScalarExpr::comparison_literal_operands(
                context,
                operator_def.binary_overloads(),
                lexpr,
                rexpr,
            )
        } else {
            (lexpr, rexpr)
        };
        let resolved_bin_op =
            Self::resolve_overload_binary(context, name, operator_def, lexpr, rexpr)?;
        resolved_bin_op.into_call_site_expr(context, name)
    }
}
