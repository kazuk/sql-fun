use crate::{
    names::OperatorName,
    sem::{
        AnalysisError, OperatorDefinition, OperatorLookupService, ParseContext, ResolvedOperator,
        SemScalarExpr,
        scalar_expr::arith_expr::{ArithExpr, UndefinedOperatorCallSite},
    },
};

impl ArithExpr {
    pub(crate) fn build_op<'context, TParseContext>(
        context: &'context mut TParseContext,
        name: &OperatorName,
        lexpr: Option<SemScalarExpr>,
        rexpr: Option<SemScalarExpr>,
    ) -> Result<(SemScalarExpr, &'context mut TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let definition =
            OperatorLookupService::new(context).visible(name, lexpr.is_some(), rexpr.is_some());
        let binding = ResolvedOperator::from_visible(context, name, definition.as_ref());
        let (mut expression, context) =
            Self::build_op_from_visible(context, name, lexpr, rexpr, definition)?;
        expression.set_operator_binding(binding);
        Ok((expression, context))
    }

    pub(crate) fn build_op_from_visible<'context, TParseContext: ParseContext>(
        context: &'context mut TParseContext,
        name: &OperatorName,
        lexpr: Option<SemScalarExpr>,
        rexpr: Option<SemScalarExpr>,
        definition: Option<OperatorDefinition>,
    ) -> Result<(SemScalarExpr, &'context mut TParseContext), AnalysisError> {
        if let Some(operator_def) = definition {
            let binary = lexpr.is_some() && rexpr.is_some();
            let requires_type = |value: &SemScalarExpr| {
                if binary {
                    Self::binary_operand_type(context, value).is_none()
                } else {
                    value.get_type().is_none()
                }
            };
            if lexpr.as_ref().is_some_and(requires_type)
                || rexpr.as_ref().is_some_and(requires_type)
            {
                return Ok((Self::deferred_operator(name, lexpr, rexpr), context));
            }
            match (lexpr, rexpr) {
                (Some(l), Some(r)) => {
                    Self::build_binary_op_resolved(context, name, l, r, operator_def)
                }
                (None, None) => AnalysisError::raise_unexpected_input("lexpr, rexpr both None")?,
                (Some(a), None) => {
                    let resolved = Self::resolve_overload_unary(context, name, operator_def, a)?;
                    resolved.into_left_unary_call_site_expr(context, name)
                }
                (None, Some(a)) => {
                    let resolved = Self::resolve_overload_unary(context, name, operator_def, a)?;
                    resolved.into_right_unary_call_site_expr(context, name)
                }
            }
        } else {
            tracing::trace!("operator not found in context");
            UndefinedOperatorCallSite::undefined_operator_resolved(context, name, lexpr, rexpr)
        }
    }
}

#[cfg(test)]
mod test_arith_expr_build_op {
    use crate::{
        catalog_objects::Cast,
        names::{OperatorName, ValidOperatorName},
        sem::{
            BinaryOperatorDefinition, CastContext, OperatorDefinition, SemScalarExpr,
            TypeReference, UnaryOperatorDefinition,
            scalar_expr::{arith_expr::ArithExpr, const_expr::ScalarConstExpr},
        },
        test_helpers::{TestParseContext, test_context},
    };

    #[rstest::rstest]
    #[case("+", Some(10), Some(10))]
    #[case("~", None, Some(10))]
    #[case("^", Some(10), None)]
    fn test_build_op(
        mut test_context: TestParseContext,
        #[case] op_name: &str,
        #[case] left: Option<i32>,
        #[case] right: Option<i32>,
    ) -> ::testresult::TestResult {
        let name = OperatorName::Valid(ValidOperatorName::new(op_name));
        let ty_ref = TypeReference::from_master_type_name("int4");

        test_context.set_get_implicit_cast_result(
            &ty_ref,
            &ty_ref,
            Some(Cast::new(CastContext::NoConversion)),
        );

        let op_def = match (left, right) {
            (Some(_), Some(_)) => {
                let binary = BinaryOperatorDefinition::new(&ty_ref, &ty_ref, &ty_ref, true);
                OperatorDefinition::Binary(vec![binary])
            }
            (Some(_), None) => {
                let unary = UnaryOperatorDefinition::new(&ty_ref, &ty_ref, true);
                OperatorDefinition::LeftUnary(vec![unary])
            }
            (None, Some(_)) => {
                let unary = UnaryOperatorDefinition::new(&ty_ref, &ty_ref, true);
                OperatorDefinition::RightUnary(vec![unary])
            }
            _ => unreachable!(),
        };

        test_context.set_get_operator_op_result(
            &name,
            left.is_some(),
            right.is_some(),
            Some(&op_def),
        );

        let left = left.map(|v| SemScalarExpr::new_const(ScalarConstExpr::new_integer(v)));
        let right = right.map(|v| SemScalarExpr::new_const(ScalarConstExpr::new_integer(v)));

        ArithExpr::build_op(&mut test_context, &name, left, right)?;
        Ok(())
    }
}
