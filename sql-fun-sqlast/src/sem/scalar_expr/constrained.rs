use crate::sem::{
    AnalysisError, FuncCallExpr, IndirectionExpr, InputTypeConstraint, OperatorIdentity,
    ParameterConstraints, ParseContext, QueryNameResolution, ResolvedOperator, ResolvedTypes,
    SemScalarExpr, TypeReference,
    scalar_expr::{
        TypeCastExpr,
        cast_expr::{ConversionNullability, ConversionRoutineMetadata},
        func_call::FunctionBinding,
    },
    traversal::{SemanticVisitor, SemanticVisitorMut},
};

/// A parameter-dependent expression whose admissible types remain SQL constraints.
/// Rust type selection is a later processing stage.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ConstrainedExpr {
    operation: String,
    #[serde(default)]
    operator_binding: Option<Box<ResolvedOperator>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operator_declaration: Option<Box<OperatorIdentity>>,
    #[serde(skip)]
    binding_validation_pending: bool,
    #[serde(default)]
    cast_binding: Option<QueryNameResolution>,
    #[serde(skip)]
    conversion_routine: ConversionRoutineMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cast_element_result_may_be_null: Option<bool>,
    #[serde(default)]
    semantic_call: Option<Box<FunctionBinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    indirection: Option<Box<IndirectionExpr>>,
    arguments: Vec<SemScalarExpr>,
    types: ResolvedTypes,
    not_null: Option<bool>,
    name: String,
    #[serde(skip)]
    node: Option<usize>,
}

impl ConstrainedExpr {
    pub(crate) fn new(
        node: usize,
        operation: &str,
        arguments: &[SemScalarExpr],
        types: &InputTypeConstraint,
        not_null: Option<bool>,
        name: &str,
    ) -> Self {
        Self {
            node: Some(node),
            operation: operation.to_owned(),
            operator_binding: None,
            operator_declaration: None,
            binding_validation_pending: false,
            cast_binding: None,
            conversion_routine: ConversionRoutineMetadata::default(),
            cast_element_result_may_be_null: None,
            semantic_call: None,
            indirection: None,
            arguments: arguments.to_vec(),
            types: types.into(),
            not_null,
            name: name.to_owned(),
        }
    }
    pub(crate) fn retain_indirection(&mut self, value: &IndirectionExpr) {
        self.name = value.projection_name().to_owned();
        self.indirection = Some(Box::new(value.clone()));
    }
    /// Structured array or composite access retained during parameter inference.
    pub fn indirection(&self) -> Option<&IndirectionExpr> {
        self.indirection.as_deref()
    }
    pub(crate) fn retain_semantic_call(&mut self, call: &FuncCallExpr) {
        self.name = call.name().local_name();
        self.semantic_call = Some(Box::new(call.binding_snapshot()));
    }
    /// Original function binding and modifiers, when this represents a function.
    pub fn function_binding(&self) -> Option<&FunctionBinding> {
        self.semantic_call.as_deref()
    }
    pub(super) fn retain_cast_binding(&mut self, cast: &TypeCastExpr) {
        self.cast_binding = Some(cast.resolution().clone());
        self.conversion_routine = cast.conversion_routine().clone();
    }
    /// Target-name resolution for a parameter-dependent cast.
    pub const fn cast_binding(&self) -> Option<&QueryNameResolution> {
        self.cast_binding.as_ref()
    }
    pub(crate) fn retain_operator_binding(&mut self, binding: &ResolvedOperator) {
        self.binding_validation_pending = self
            .arguments
            .iter()
            .any(SemScalarExpr::needs_type_inference);
        self.operator_binding = Some(Box::new(binding.clone()));
    }
    /// Completed operator lookup for a parameter-dependent operator expression.
    pub fn operator_binding(&self) -> Option<&ResolvedOperator> {
        self.operator_binding.as_deref()
    }
    pub(crate) fn operator_declaration(&self) -> Option<&OperatorIdentity> {
        self.operator_declaration.as_deref()
    }

    /// SQL operation represented by this expression.
    pub fn operation(&self) -> &str {
        &self.operation
    }
    /// Direct operation operands, preserving numbered parameter references.
    /// Structured access operands are retained by [`Self::indirection`].
    pub fn arguments(&self) -> &[SemScalarExpr] {
        &self.arguments
    }
    /// Admissible output types, retaining alternatives without picking a Rust type.
    pub const fn types(&self) -> &ResolvedTypes {
        &self.types
    }
    pub(crate) const fn node(&self) -> Option<usize> {
        self.node
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn single_type(&self) -> Option<TypeReference> {
        self.types.single_type()
    }
    pub(crate) const fn is_not_null(&self) -> Option<bool> {
        self.not_null
    }
}

impl ConstrainedExpr {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(indirection) = &mut self.indirection {
            indirection.walk(visitor)?;
        }
        if let Some(call) = &mut self.semantic_call {
            call.walk(visitor)?;
        }
        for value in &mut self.arguments {
            value.walk(visitor)?;
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(binding) = &self.cast_binding {
            binding.visit_type(visitor)?;
            self.conversion_routine.visit(visitor)?;
        }
        if let Some(indirection) = &self.indirection {
            indirection.visit(visitor)?;
        }
        if let Some(call) = &self.semantic_call {
            call.visit(visitor)?;
        }
        for value in &self.arguments {
            value.visit(visitor)?;
        }
        Ok(())
    }
}

impl ConstrainedExpr {
    pub(super) fn canonicalize_grouping_key(&mut self) {
        self.node = None;
        self.binding_validation_pending = false;
        if let Some(binding) = &mut self.operator_binding {
            binding.canonicalize_grouping_key();
        }
    }
    pub(crate) fn apply_constraints(&mut self, constraints: &ParameterConstraints) {
        let Some(node) = self.node else {
            return;
        };
        let domain = constraints.node_domain(node);
        if !domain.is_any() {
            self.types = domain.into();
        }
        if let Some(indirection) = &mut self.indirection {
            indirection.set_result_type(&domain.single_type());
        }
    }
}

impl ConstrainedExpr {
    pub(crate) fn function_call(&self) -> Option<FuncCallExpr> {
        self.semantic_call
            .as_ref()
            .map(|binding| binding.invocation(&self.arguments))
    }
    fn finalize_cast(&mut self, context: &impl ParseContext) {
        if let Some(QueryNameResolution::Type(target)) = &self.cast_binding
            && let [argument] = self.arguments.as_slice()
        {
            let conversion = TypeCastExpr::resolved_conversion(context, argument, target);
            self.conversion_routine.retain(conversion.as_ref());
            let nullability = ConversionNullability::analyze(context, conversion.as_ref());
            self.cast_element_result_may_be_null = nullability.element();
            self.not_null = if nullability.result() {
                Some(false)
            } else if self.cast_element_result_may_be_null.is_some()
                || (argument.as_array().is_some() && argument.get_type().as_ref() == Some(target))
            {
                // Element conversions preserve the outer array nullability.
                argument.is_not_null()
            } else {
                None
            };
        }
    }

    pub(crate) fn finalize_bindings(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.finalize_cast(context);
        if let Some(binding) = &mut self.semantic_call
            && !binding.finalize(context, &mut self.arguments, &mut self.not_null)?
        {
            self.types = ResolvedTypes::types([]);
        }
        if self.binding_validation_pending
            && let Some(binding) = &self.operator_binding
            && let Some((types, declaration)) =
                binding.validate_application_inputs(&self.arguments, context)?
        {
            self.types = types.into();
            self.operator_declaration = declaration.map(Box::new);
            self.binding_validation_pending = false;
        }
        Ok(())
    }
}

impl ConstrainedExpr {
    pub(crate) const fn finish_inference(&mut self) {
        self.node = None;
        self.binding_validation_pending = false;
    }
}

#[cfg(test)]
mod test_conversion_routine_structure {
    use crate::{
        sem::{
            CastContext, ConstrainedExpr, InputTypeConstraint, PgBuiltInType, ResolvedCast,
            ScalarConstExpr, SemScalarExpr, scalar_expr::TypeCastExpr,
        },
        test_helpers::cast_catalog::{assert_same_cast_structure, function_cast},
    };

    #[test]
    fn retained_routine_preserves_constrained_cast_structure() -> testresult::TestResult {
        let target = PgBuiltInType::text();
        let operand = SemScalarExpr::Const(ScalarConstExpr::new_integer(1));
        let mut cast = ConstrainedExpr::new(
            0,
            "CAST",
            std::slice::from_ref(&operand),
            &InputTypeConstraint::exact(&target),
            None,
            "",
        );
        cast.retain_cast_binding(&TypeCastExpr::from_resolved(&target, &operand));
        let mut bound = cast.clone();
        let conversion = ResolvedCast::direct(&function_cast(
            &PgBuiltInType::int4(),
            CastContext::explicit(),
        ));
        bound.conversion_routine.retain(Some(&conversion));

        assert_same_cast_structure(&cast, &bound)
    }
}
crate::sem::definition::definition_struct!(ConstrainedExpr {
    plain: [operation],
    nested: [operator_binding, semantic_call, indirection, arguments],
    analysis: [
        operator_declaration,
        binding_validation_pending,
        conversion_routine,
        cast_binding,
        cast_element_result_may_be_null,
        types,
        not_null,
        name,
        node
    ],
});
