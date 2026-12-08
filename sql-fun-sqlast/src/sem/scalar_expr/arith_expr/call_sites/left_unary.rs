use crate::{
    names::OperatorName,
    sem::{
        AnalysisError, ParseContext, ResolvedOperator, SemScalarExpr, TypeReference,
        UnaryOperatorDefinition,
        parameter_resolution::ParameterResolution,
        scalar_expr::arith_expr::ArithExpr,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LeftUnaryCallSite {
    operator_name: OperatorName,
    #[serde(default)]
    binding: Option<Box<ResolvedOperator>>,
    operator_def: UnaryOperatorDefinition,
    arg: SemScalarExpr,
}

impl LeftUnaryCallSite {
    pub fn op_left_unary<TParseContext>(
        mut context: TParseContext,
        name: &OperatorName,
        operator_def: UnaryOperatorDefinition,
        lexpr: SemScalarExpr,
    ) -> Result<(SemScalarExpr, TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let (value, _) = Self::op_left_unary_resolved(&mut context, name, operator_def, lexpr)?;
        Ok((value, context))
    }
}

#[cfg(test)]
mod test_left_unary_call_site {
    use crate::{
        names::{OperatorName, ValidOperatorName},
        sem::{
            SemScalarExpr, TypeReference, UnaryOperatorDefinition,
            scalar_expr::{
                arith_expr::call_sites::left_unary::LeftUnaryCallSite, const_expr::ScalarConstExpr,
            },
        },
        test_helpers::{TestParseContext, test_context},
    };

    use ::testresult::TestResult;

    #[rstest::rstest]
    fn test_op_left_unary(test_context: TestParseContext) -> TestResult {
        let type_ref = TypeReference::from_master_type_name("int4");

        let operator_def = UnaryOperatorDefinition::new(&type_ref, &type_ref, true);
        let expr = SemScalarExpr::new_const(ScalarConstExpr::new_integer(10));

        LeftUnaryCallSite::op_left_unary(
            test_context,
            &OperatorName::Valid(ValidOperatorName::new("+")),
            operator_def,
            expr.clone(),
        )?;
        Ok(())
    }
}

impl LeftUnaryCallSite {
    pub(crate) fn op_left_unary_resolved<'context, TParseContext>(
        context: &'context mut TParseContext,
        name: &OperatorName,
        operator_def: UnaryOperatorDefinition,
        lexpr: SemScalarExpr,
    ) -> Result<(SemScalarExpr, &'context mut TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let call_site = Self {
            operator_name: name.clone(),
            binding: None,
            operator_def,
            arg: lexpr,
        };
        Ok((
            SemScalarExpr::Arith(ArithExpr::OpLeftUnary(Box::new(call_site))),
            context,
        ))
    }

    pub fn is_not_null(&self) -> Option<bool> {
        self.arg.is_not_null()
    }

    pub const fn get_return_type(&self) -> &TypeReference {
        self.operator_def.get_return_type()
    }

    pub const fn is_strict(&self) -> bool {
        self.operator_def.is_strict()
    }
}

impl LeftUnaryCallSite {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.arg.walk(visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.arg.visit(visitor)?;
        Ok(())
    }
}

impl LeftUnaryCallSite {
    pub(crate) fn collect_constraints(
        &self,
        parameters: &mut ParameterResolution<'_>,
        context: &mut impl ParseContext,
    ) -> Result<Option<SemScalarExpr>, AnalysisError> {
        if let Some(binding) = &self.binding {
            binding.infer(parameters, context, Some(&self.arg), None)
        } else {
            parameters.operator(context, &self.operator_name, Some(&self.arg), None)
        }
    }
}

impl LeftUnaryCallSite {
    pub(crate) fn set_binding(&mut self, binding: ResolvedOperator) {
        self.binding = Some(Box::new(binding));
    }
    pub(crate) fn binding(&self) -> Option<&ResolvedOperator> {
        self.binding.as_deref()
    }
}

crate::sem::definition::definition_struct!(LeftUnaryCallSite {
    plain: [operator_name],
    nested: [arg],
    analysis: [binding, operator_def],
});
