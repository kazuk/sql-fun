use crate::sem::CommonType;
use crate::sem::OperatorLookupService;
use crate::{
    ast::Dialect,
    names::{AliasName, OperatorName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ArithExpr, BinaryOperatorDefinition, InputTypeConstraint,
        OperatorDefinition, ParameterConstraints, ParseContext, PgBuiltInType, ResolvedOperator,
        ResolvedTypes, SelectStatement, SemScalarExpr, TypeReference,
        parameter_resolution::ParameterResolution,
        problem::MembershipProblem,
        scalar_expr::{SemScalarExprNode, arith_expr::UndefinedOperatorCallSite},
        traversal::{RelationRenamer, SemanticVisitor, SemanticVisitorMut},
    },
};

/// An analyzed IN/NOT IN predicate. Operands retain their bindings independently
/// of the comparisons and common-type projections derived from them.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MembershipExpr {
    left: SemScalarExpr,
    right: MembershipOperands,
    negated: bool,
    binding: Option<MembershipOperator>,
    comparisons: MembershipComparisons,
    types: ResolvedTypes,
    invalid: bool,
    comparison_not_null: Option<bool>,
    #[serde(skip)]
    node: Option<usize>,
}

#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
struct MembershipComparisons {
    values: Vec<MembershipComparison>,
}

impl MembershipComparisons {
    fn as_slice(&self) -> &[MembershipComparison] {
        &self.values
    }

    fn clear(&mut self) {
        self.values.clear();
    }

    fn push(&mut self, comparison: MembershipComparison) {
        self.values.push(comparison);
    }

    fn expressions(&self) -> Vec<SemScalarExpr> {
        self.values
            .iter()
            .filter_map(|comparison| comparison.expression().cloned())
            .collect()
    }

    fn operators_not_null(&self, context: &impl ParseContext) -> Option<bool> {
        self.values.iter().try_fold(true, |guaranteed, comparison| {
            let declaration = comparison.expression()?.operator_declaration()?;
            let not_null = context.operator_result_is_not_null(declaration.name())?;
            Some(guaranteed && not_null)
        })
    }
    fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for comparison in &mut self.values {
            comparison.rename_relation(old, new);
        }
    }
    fn apply_constraints(
        &mut self,
        context: &mut impl ParseContext,
        constraints: &ParameterConstraints,
    ) -> Result<(), AnalysisError> {
        for comparison in &mut self.values {
            comparison.apply_constraints(context, constraints)?;
        }
        Ok(())
    }
    fn finalize_bindings(&mut self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        for comparison in &mut self.values {
            if let Some(expression) = &mut comparison.expression {
                expression.finalize_bindings(context)?;
            }
        }
        Ok(())
    }
    fn walk(&mut self, visitor: &mut impl SemanticVisitorMut) -> Result<(), AnalysisError> {
        for comparison in &mut self.values {
            comparison.left.walk(visitor)?;
            comparison.right.walk(visitor)?;
            if let Some(expression) = &mut comparison.expression {
                expression.walk(visitor)?;
            }
        }
        Ok(())
    }
    fn is_not_null(&self, comparison_not_null: Option<bool>) -> Option<bool> {
        if self
            .values
            .iter()
            .all(MembershipComparison::inputs_not_null)
        {
            if self.values.is_empty() {
                Some(true)
            } else {
                comparison_not_null
            }
        } else {
            None
        }
    }

    fn visit_operators(&self, visitor: &mut impl SemanticVisitor) {
        for comparison in &self.values {
            if let Some(expression) = comparison.expression()
                && let Some(identity) = expression.operator_declaration()
            {
                visitor.operator_overload(identity);
            }
        }
    }
}

// Keep processing-specific candidate storage on membership, without changing
// the shared operator binding model or repeating lookup in later visitors.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct MembershipOperator {
    binding: ResolvedOperator,
    candidates: Option<Vec<BinaryOperatorDefinition>>,
}
impl MembershipOperator {
    fn resolve(context: &impl ParseContext, name: &OperatorName) -> Self {
        let definition = OperatorLookupService::new(context).visible(name, true, true);
        let binding = ResolvedOperator::from_visible(context, name, definition.as_ref());
        let candidates = match definition {
            Some(OperatorDefinition::Binary(candidates)) => Some(candidates),
            _ => None,
        };
        Self {
            binding,
            candidates,
        }
    }
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
enum MembershipOperands {
    List(Vec<SemScalarExpr>),
    Query(Box<SelectStatement>),
}
impl MembershipOperands {
    fn list(values: &[SemScalarExpr]) -> Self {
        Self::List(values.to_vec())
    }
    fn query(query: &SelectStatement) -> Self {
        Self::Query(Box::new(query.clone()))
    }
    fn values(&self) -> Vec<SemScalarExpr> {
        match self {
            Self::List(values) => values.clone(),
            Self::Query(query) => query.result_columns().membership_operands(),
        }
    }
    fn as_list(&self) -> Option<&[SemScalarExpr]> {
        match self {
            Self::List(values) => Some(values),
            _ => None,
        }
    }
    fn as_query(&self) -> Option<&SelectStatement> {
        match self {
            Self::Query(query) => Some(query),
            _ => None,
        }
    }
    fn pending(&self) -> bool {
        self.as_query()
            .is_some_and(SelectStatement::has_pending_stars)
    }
    fn walk<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        match self {
            Self::List(values) => {
                for value in values {
                    value.walk(visitor)?;
                }
                Ok(())
            }
            Self::Query(query) => query.walk(visitor),
        }
    }
    fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        match self {
            Self::List(values) => {
                for value in values {
                    value.visit(visitor)?;
                }
                Ok(())
            }
            Self::Query(query) => query.visit(visitor),
        }
    }
    fn expand(&mut self, context: &mut impl ParseContext) -> Result<bool, AnalysisError> {
        match self {
            Self::Query(query) => query.expand_pending_stars(context),
            Self::List(_) => Ok(false),
        }
    }
}

/// One scalar comparison, including its resolved operator and argument coercions.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MembershipComparison {
    left: SemScalarExpr,
    right: SemScalarExpr,
    expression: Option<SemScalarExpr>,
}
impl MembershipComparison {
    /// Left comparison operand, including retained comparison coercions.
    pub fn left(&self) -> &SemScalarExpr {
        if let Some(expression) = &self.expression
            && let Some(argument) = expression.binary_argument(0)
        {
            argument
        } else {
            &self.left
        }
    }
    /// Right comparison operand, including retained comparison coercions.
    pub fn right(&self) -> &SemScalarExpr {
        if let Some(expression) = &self.expression
            && let Some(argument) = expression.binary_argument(1)
        {
            argument
        } else {
            &self.right
        }
    }
    /// Bound PostgreSQL comparison, or a graph-derived SQLite comparison.
    pub const fn expression(&self) -> Option<&SemScalarExpr> {
        self.expression.as_ref()
    }

    fn resolve(
        context: &mut impl ParseContext,
        left: &SemScalarExpr,
        right: &SemScalarExpr,
        operator: Option<&MembershipOperator>,
        name: &OperatorName,
        parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<Self, AnalysisError> {
        let (mut left, mut right) = if let Some(operator) = operator {
            SemScalarExpr::comparison_literal_operands(
                context,
                operator.candidates.as_deref(),
                left.clone(),
                right.clone(),
            )
        } else {
            (left.clone(), right.clone())
        };
        let expression = if let Some(operator) = operator {
            Self::resolve_operator(context, name, operator, &mut left, &mut right, parameters)?
        } else {
            parameters.map(|parameters| Self::sqlite_comparison(parameters, &left, &right))
        };
        Ok(Self {
            left,
            right,
            expression,
        })
    }

    fn resolve_operator(
        context: &mut impl ParseContext,
        name: &OperatorName,
        operator: &MembershipOperator,
        left: &mut SemScalarExpr,
        right: &mut SemScalarExpr,
        parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<Option<SemScalarExpr>, AnalysisError> {
        let binding = &operator.binding;
        if binding.resolution().is_resolved() {
            if let Some(parameters) = parameters {
                Self::prepare_literal(left, parameters);
                Self::prepare_literal(right, parameters);
                if let Some(mut result) =
                    binding.infer(parameters, context, Some(left), Some(right))?
                {
                    result.retain_operator_binding(binding);
                    return Ok(Some(result));
                }
            } else if left.requires_argument_type() || right.requires_argument_type() {
                return Ok(None);
            }
        }
        Self::bound(context, name, operator, left, right).map(Some)
    }

    fn prepare_literal(operand: &mut SemScalarExpr, parameters: &mut ParameterResolution<'_>) {
        // The comparison supplies the SQL target of an unknown literal.
        if SemScalarExpr::common_type_input(operand) == Some(CommonType::unknown()) {
            *operand = parameters.operation(
                "membership literal",
                std::slice::from_ref(operand),
                &InputTypeConstraint::any(),
                operand.is_not_null(),
            );
        }
    }

    fn sqlite_comparison(
        parameters: &mut ParameterResolution<'_>,
        left: &SemScalarExpr,
        right: &SemScalarExpr,
    ) -> SemScalarExpr {
        let required = left.is_not_null() == Some(true) && right.is_not_null() == Some(true);
        parameters.operation(
            "SQLite membership comparison",
            &[left.clone(), right.clone()],
            &InputTypeConstraint::exact(&PgBuiltInType::int4()),
            if required { Some(true) } else { None },
        )
    }
    fn bound(
        context: &mut impl ParseContext,
        name: &OperatorName,
        operator: &MembershipOperator,
        left: &SemScalarExpr,
        right: &SemScalarExpr,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let mut value = if let Some(candidates) = &operator.candidates {
            ArithExpr::build_binary_op_resolved(
                context,
                name,
                left.clone(),
                right.clone(),
                OperatorDefinition::binary(candidates),
            )?
            .0
        } else {
            UndefinedOperatorCallSite::undefined_operator_resolved(
                context,
                name,
                Some(left.clone()),
                Some(right.clone()),
            )?
            .0
        };
        value.set_operator_binding(operator.binding.clone());
        Ok(value)
    }
    fn inputs_not_null(&self) -> bool {
        self.left().is_not_null() == Some(true) && self.right().is_not_null() == Some(true)
    }
    fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        let mut visitor = RelationRenamer::new(old, new);
        self.left.walk(&mut visitor).expect("relation rename");
        self.right.walk(&mut visitor).expect("relation rename");
        if let Some(expression) = &mut self.expression {
            expression.walk(&mut visitor).expect("relation rename");
        }
    }
    fn apply_constraints(
        &mut self,
        context: &mut impl ParseContext,
        constraints: &ParameterConstraints,
    ) -> Result<(), AnalysisError> {
        let mut visitor = ApplyConstraints {
            context,
            constraints,
        };
        self.left.walk(&mut visitor)?;
        self.right.walk(&mut visitor)?;
        if let Some(expression) = &mut self.expression {
            expression.walk(&mut visitor)?;
        }
        Ok(())
    }
}

struct ApplyConstraints<'a, C> {
    context: &'a mut C,
    constraints: &'a ParameterConstraints,
}
impl<C: ParseContext> SemanticVisitorMut for ApplyConstraints<'_, C> {
    fn expression(&mut self, value: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        value.apply_constraints(self.context, self.constraints)
    }
}

impl MembershipExpr {
    fn new(
        context: &impl ParseContext,
        left: &SemScalarExpr,
        right: MembershipOperands,
        negated: bool,
    ) -> Self {
        let name = OperatorName::from_parts(None, if negated { "<>" } else { "=" });
        let binding = if context.dialect() == Dialect::postgres() {
            Some(MembershipOperator::resolve(context, &name))
        } else {
            None
        };
        let result = if context.dialect() == Dialect::sqlite() {
            PgBuiltInType::int4()
        } else {
            PgBuiltInType::bool()
        };
        Self {
            left: left.clone(),
            right,
            negated,
            binding,
            comparisons: MembershipComparisons::default(),
            types: ResolvedTypes::exact(&result),
            invalid: false,
            comparison_not_null: None,
            node: None,
        }
    }
    pub(crate) fn list(
        context: &mut impl ParseContext,
        left: &SemScalarExpr,
        values: &[SemScalarExpr],
        negated: bool,
    ) -> Result<Self, AnalysisError> {
        let mut value = Self::new(context, left, MembershipOperands::list(values), negated);
        value.analyze(context, None)?;
        Ok(value)
    }
}

#[cfg(test)]
mod construction_tests {
    use crate::{
        names::OperatorName,
        sem::{ScalarConstExpr, scalar_expr::membership::MembershipExpr},
        test_helpers::TestParseContext,
    };

    use crate::sem::{PgBuiltInType, SemScalarExpr};

    #[rstest::rstest]
    fn custom_comparison_nullability_is_conservative(
        #[values(true, false)] strict: bool,
    ) -> testresult::TestResult {
        let mut context = TestParseContext::default();
        context.setup_type(PgBuiltInType::int4());
        context.setup_binary("=", "int4", "int4", "bool", strict);
        let value = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let predicate = SemScalarExpr::membership(MembershipExpr::list(
            &mut context,
            &value,
            std::slice::from_ref(&value),
            false,
        )?);
        assert_eq!(predicate.is_not_null(), None);
        Ok(())
    }

    #[test]
    fn non_boolean_comparison_is_rejected_and_retained() -> testresult::TestResult {
        let mut context = TestParseContext::default();
        context.setup_type(PgBuiltInType::int4());
        context.setup_binary("=", "int4", "int4", "int4", true);
        let value = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let predicate =
            MembershipExpr::list(&mut context, &value, std::slice::from_ref(&value), false)?;
        assert!(context.has_reported_problem("membership_comparison_result"));
        assert_eq!(predicate.types().admissible_types(), Some(&[][..]));
        assert!(predicate.binding().unwrap().resolution().is_resolved());
        assert_eq!(
            predicate.comparisons()[0].expression().unwrap().get_type(),
            Some(PgBuiltInType::int4())
        );
        Ok(())
    }

    #[test]
    fn missing_comparison_retains_failed_binding() -> testresult::TestResult {
        let mut context = TestParseContext::default();
        context.setup_type(PgBuiltInType::int4());
        let value = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let predicate =
            MembershipExpr::list(&mut context, &value, std::slice::from_ref(&value), false)?;
        assert!(context.has_reported_problem("undefined_operator"));
        assert!(!predicate.binding().unwrap().resolution().is_resolved());
        assert_eq!(predicate.comparisons().len(), 1);
        Ok(())
    }

    #[rstest::rstest]
    fn preserves_operator_candidates_after_catalog_changes(
        #[values(true, false)] remove: bool,
    ) -> testresult::TestResult {
        let mut context = TestParseContext::default();
        context.setup_type(PgBuiltInType::int4());
        context.setup_binary("=", "int4", "int4", "bool", true);
        let value = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let mut predicate =
            MembershipExpr::list(&mut context, &value, std::slice::from_ref(&value), false)?;
        if remove {
            context.set_get_operator_op_result(
                &OperatorName::from_parts(None, "="),
                true,
                true,
                None,
            );
        } else {
            context.setup_binary("=", "int4", "int4", "int4", true);
        }
        predicate.analyze(&mut context, None)?;
        assert_eq!(
            predicate.comparisons()[0].expression().unwrap().get_type(),
            Some(PgBuiltInType::bool())
        );
        assert!(predicate.binding().unwrap().resolution().is_resolved());
        assert!(!context.has_reported_problem("membership_comparison_result"));
        assert!(!context.has_reported_problem("undefined_operator"));
        Ok(())
    }
}

impl MembershipExpr {
    pub(crate) fn query(
        context: &mut impl ParseContext,
        left: &SemScalarExpr,
        query: &SelectStatement,
    ) -> Result<Self, AnalysisError> {
        let mut value = Self::new(context, left, MembershipOperands::query(query), false);
        value.right.walk(&mut UnknownOutput { context, depth: 0 })?;
        value.analyze(context, None)?;
        Ok(value)
    }
    pub(super) fn sqlite_negation(&self) -> Option<Self> {
        if self.binding.is_some() {
            return None;
        }
        let mut result = self.clone();
        result.negated = !result.negated;
        Some(result)
    }
    /// Analyzed left operand, including all row fields.
    pub const fn left(&self) -> &SemScalarExpr {
        &self.left
    }
    /// Analyzed list operands, when the RHS is a list.
    pub fn values(&self) -> Option<&[SemScalarExpr]> {
        self.right.as_list()
    }
    /// Analyzed child query, when the RHS is a subquery.
    pub fn subquery(&self) -> Option<&SelectStatement> {
        self.right.as_query()
    }
    /// Whether this node represents NOT IN. PostgreSQL query NOT IN uses a NOT wrapper.
    pub const fn negated(&self) -> bool {
        self.negated
    }
    /// Completed operator-name lookup, absent for SQLite's builtin comparison.
    pub const fn binding(&self) -> Option<&ResolvedOperator> {
        match &self.binding {
            Some(operator) => Some(&operator.binding),
            None => None,
        }
    }
    /// Scalar comparisons, ordered by RHS operand and row-field position.
    pub fn comparisons(&self) -> &[MembershipComparison] {
        self.comparisons.as_slice()
    }
    /// Predicate result domain, empty for an invalid membership operation.
    pub const fn types(&self) -> &ResolvedTypes {
        &self.types
    }

    fn fail(
        &mut self,
        context: &mut impl ParseContext,
        problem: MembershipProblem,
    ) -> Result<(), AnalysisError> {
        self.invalid = true;
        self.types = ResolvedTypes::types([]);
        context.report_analysis_problem(AnalysisProblem::membership(problem))
    }
    fn analyze(
        &mut self,
        context: &mut impl ParseContext,
        parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<(), AnalysisError> {
        if self.invalid || self.right.pending() {
            return Ok(());
        }
        self.comparisons.clear();
        let values = self.right.values();
        if self.right.as_query().is_some() {
            self.compare_query_outputs(context, &values, parameters)?;
        } else {
            self.analyze_list(context, &values, parameters)?;
        }
        self.update_comparison_nullability(context);
        Ok(())
    }

    fn update_comparison_nullability(&mut self, context: &impl ParseContext) {
        self.comparison_not_null = if self.binding.is_none() {
            Some(true)
        } else {
            self.comparisons.operators_not_null(context)
        };
    }

    fn compare_query_outputs(
        &mut self,
        context: &mut impl ParseContext,
        values: &[SemScalarExpr],
        mut parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<(), AnalysisError> {
        let left_fields = self.left.membership_fields().to_vec();
        if left_fields.len() != values.len() {
            return self.fail(
                context,
                MembershipProblem::width(left_fields.len(), values.len()),
            );
        }
        for (left, right) in left_fields.iter().zip(values) {
            self.compare_scalar(context, left, right, parameters.as_deref_mut())?;
        }
        Ok(())
    }

    fn analyze_list(
        &mut self,
        context: &mut impl ParseContext,
        values: &[SemScalarExpr],
        mut parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<(), AnalysisError> {
        let group = CommonListGroup::new(context, &self.left, values);
        let mut target = None;
        if let Some(inputs) = group.inputs(&self.left, values) {
            let types: Option<Vec<_>> = inputs
                .iter()
                .map(SemScalarExpr::common_type_input)
                .collect();
            if let Some(types) = types {
                // A scalar-array common type is optional. PostgreSQL falls back
                // to independent comparisons when the list has no common type.
                if let Ok(ty) = CommonType::select_common_type(context, &types)
                    && !ty.is_record()
                {
                    target = Some(ty);
                }
            } else if let Some(parameters) = parameters.as_deref_mut() {
                let common = parameters.membership_common(context, &inputs)?;
                return self.compare_projected_list(context, values, &group, &common, parameters);
            }
        }
        let left = self.left.clone();
        for (index, value) in values.iter().enumerate() {
            let right = if group.contains(index)
                && let Some(target) = &target
            {
                SemScalarExpr::wrap_resolved_implicit_cast(context, target, value)?
            } else {
                value.clone()
            };
            self.compare(context, &left, &right, parameters.as_deref_mut())?;
        }
        Ok(())
    }

    fn compare_projected_list(
        &mut self,
        context: &mut impl ParseContext,
        values: &[SemScalarExpr],
        group: &CommonListGroup,
        common: &SemScalarExpr,
        parameters: &mut ParameterResolution<'_>,
    ) -> Result<(), AnalysisError> {
        // The projection retains the grouped operands and their graph relationships.
        let left = self.left.clone();
        self.compare(context, &left, common, Some(parameters))?;
        for (index, right) in values.iter().enumerate() {
            if !group.contains(index) {
                self.compare(context, &left, right, Some(parameters))?;
            }
        }
        Ok(())
    }

    fn compare(
        &mut self,
        context: &mut impl ParseContext,
        left: &SemScalarExpr,
        right: &SemScalarExpr,
        parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<(), AnalysisError> {
        // Row comparisons use semantic field operations, retaining the
        // original rows on the membership node.
        if left.is_membership_row() && right.is_membership_row() {
            let left_fields = left.membership_fields();
            let right_fields = right.membership_fields();
            if left_fields.len() != right_fields.len() {
                return self.fail(
                    context,
                    MembershipProblem::width(left_fields.len(), right_fields.len()),
                );
            }
            let mut parameters = parameters;
            for (left, right) in left_fields.iter().zip(right_fields) {
                // A nested row is a composite field here. Its comparison uses
                // record equality rather than another SQL row-constructor test.
                self.compare_scalar(context, left, right, parameters.as_deref_mut())?;
            }
            return Ok(());
        }
        self.compare_scalar(context, left, right, parameters)
    }
    fn compare_scalar(
        &mut self,
        context: &mut impl ParseContext,
        left: &SemScalarExpr,
        right: &SemScalarExpr,
        parameters: Option<&mut ParameterResolution<'_>>,
    ) -> Result<(), AnalysisError> {
        let name = OperatorName::from_parts(None, if self.negated { "<>" } else { "=" });
        let comparison = MembershipComparison::resolve(
            context,
            left,
            right,
            self.binding.as_ref(),
            &name,
            parameters,
        )?;
        if self.binding.is_some()
            && let Some(expression) = &comparison.expression
            && let Some(ty) = expression.get_type()
            && !ty.same_catalog_type(&PgBuiltInType::bool(), context)
        {
            self.fail(context, MembershipProblem::comparison_result(&ty))?;
        }
        if self
            .binding
            .as_ref()
            .is_some_and(|operator| !operator.binding.resolution().is_resolved())
            || (self.binding.is_some()
                && comparison
                    .expression
                    .as_ref()
                    .is_some_and(|value| value.get_type().is_none())
                && !left.requires_argument_type()
                && !right.requires_argument_type())
        {
            self.invalid = true;
            self.types = ResolvedTypes::types([]);
        }
        self.comparisons.push(comparison);
        Ok(())
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.left.walk(visitor)?;
        self.right.walk(visitor)?;
        visitor.membership(self)
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.left.visit(visitor)?;
        self.right.visit(visitor)?;
        self.comparisons.visit_operators(visitor);
        visitor.membership(self)
    }
}

#[cfg(test)]
mod membership_visit_tests {
    use crate::{
        names::{OperatorName, SchemaName},
        sem::{
            AnalysisError, OperatorIdentity, ParseContext, SemScalarExpr,
            traversal::SemanticVisitor,
        },
        test_helpers::{
            heavy, membership::expression, schema_creation, statements::query_in_context,
        },
    };

    #[derive(Default)]
    struct References {
        operators: Vec<OperatorName>,
        expressions: usize,
        queries: usize,
    }

    impl SemanticVisitor for References {
        fn operator_overload(&mut self, identity: &OperatorIdentity) {
            self.operators.push(identity.name().clone());
        }
        fn enter_query(&mut self) {
            self.queries += 1;
        }
        fn enter_expression(&mut self, _: &SemScalarExpr) -> Result<(), AnalysisError> {
            self.expressions += 1;
            Ok(())
        }
    }

    #[test]
    fn membership_visits_written_inputs_once_and_keeps_selected_operators() -> testresult::TestResult
    {
        let mut context = schema_creation::child(heavy::selected_root::selected_root()?);
        context.set_search_path(&[SchemaName::from("public"), SchemaName::from("pg_catalog")]);
        let context = schema_creation::apply(
            context,
            "CREATE OPERATOR public.= (LEFTARG=int, RIGHTARG=int, FUNCTION=pg_catalog.int4eq);",
        )?;
        let (query, mut context) = query_in_context("SELECT 1 IN (SELECT 2)", context)?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        context.set_search_path(&[SchemaName::from("pg_catalog")]);
        let mut references = References::default();
        expression(&query)
            .as_membership()
            .unwrap()
            .visit(&mut references)?;
        assert_eq!(references.queries, 1);
        assert_eq!(references.expressions, 2);
        assert_eq!(
            references.operators,
            [OperatorName::from_parts(Some("public"), "=")]
        );
        Ok(())
    }
}

impl MembershipExpr {
    pub(crate) fn expand_pending_stars(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        self.right.expand(context)
    }
    pub(crate) fn collect_constraints(
        &mut self,
        parameters: &mut ParameterResolution<'_>,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.analyze(context, Some(parameters))?;
        let expressions = self.comparisons.expressions();
        let result = parameters.membership_result(
            &expressions,
            self.binding.is_some(),
            &self.types.constraint(),
            self.node,
        );
        self.node = Some(result);
        Ok(())
    }
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.comparisons.rename_relation(old, new);
    }
    pub(crate) const fn node(&self) -> Option<usize> {
        self.node
    }
    pub(crate) fn apply_constraints(
        &mut self,
        context: &mut impl ParseContext,
        constraints: &ParameterConstraints,
    ) -> Result<(), AnalysisError> {
        if let Some(node) = self.node {
            self.types = constraints.node_domain(node).into();
        }
        self.comparisons.apply_constraints(context, constraints)
    }
    pub(super) fn canonicalize_grouping_key(&mut self) {
        self.node = None;
        self.comparisons.clear();
        if let Some(binding) = &mut self.binding {
            binding.binding.canonicalize_grouping_key();
            binding.candidates = None;
        }
    }
}

impl SemScalarExprNode for MembershipExpr {
    fn get_type(&self) -> Option<TypeReference> {
        self.types.single_type()
    }
    fn is_not_null(&self) -> Option<bool> {
        if self.types.single_type().is_none() || self.invalid || self.right.pending() {
            return None;
        }
        self.comparisons.is_not_null(self.comparison_not_null)
    }
}

#[cfg(test)]
mod tests;

// RHS positions in source order eligible for PostgreSQL scalar-array comparison.
struct CommonListGroup(Vec<usize>);

impl CommonListGroup {
    fn new(context: &impl ParseContext, left: &SemScalarExpr, values: &[SemScalarExpr]) -> Self {
        if context.dialect() != Dialect::postgres() || left.is_row_constructor() {
            return Self(Vec::new());
        }
        Self(
            values
                .iter()
                .enumerate()
                .filter(|(_, value)| !contains_variable(value))
                .map(|(index, _)| index)
                .collect(),
        )
    }

    fn contains(&self, index: usize) -> bool {
        self.0.binary_search(&index).is_ok()
    }

    fn inputs(&self, left: &SemScalarExpr, values: &[SemScalarExpr]) -> Option<Vec<SemScalarExpr>> {
        if self.0.len() < 2 {
            return None;
        }
        // PostgreSQL considers the left operand first when selecting a common type.
        let mut inputs = Vec::with_capacity(self.0.len() + 1);
        inputs.push(left.clone());
        inputs.extend(self.0.iter().map(|&index| values[index].clone()));
        Some(inputs)
    }
}

// PostgreSQL's common-list grouping distinguishes references to the current
// query from references local to nested queries. Reuse completed source aliases;
// this inspection does not perform name lookup again.
fn contains_variable(value: &SemScalarExpr) -> bool {
    #[derive(Default)]
    struct Variables {
        scopes: Vec<std::collections::HashSet<String>>,
        found: bool,
    }
    impl Variables {
        fn relation(&mut self, alias: &str) {
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(alias.to_owned());
            }
        }
    }
    impl SemanticVisitorMut for Variables {
        fn enter_query(&mut self) {
            self.scopes.push(Default::default());
        }
        fn leave_query(&mut self) {
            self.scopes.pop();
        }
        fn relation(&mut self, _name: Option<&str>, alias: &str, _columns: &[String]) {
            self.relation(alias);
        }
        fn derived(&mut self, alias: &str, _columns: &[String]) {
            self.relation(alias);
        }
        fn expression(&mut self, value: &mut SemScalarExpr) -> Result<(), AnalysisError> {
            if let Some(alias) = value.membership_variable_alias() {
                self.found |= !self.scopes.iter().any(|scope| scope.contains(alias));
            }
            Ok(())
        }
    }
    let mut visitor = Variables::default();
    value
        .clone()
        .walk(&mut visitor)
        .expect("variable inspection");
    visitor.found
}

impl SemScalarExpr {
    fn membership_variable_alias(&self) -> Option<&str> {
        match self {
            Self::WholeRow(value) => value.alias().map(AliasName::as_str),
            _ => self.constraint_binding().map(|(alias, _)| alias),
        }
    }
}

struct UnknownOutput<'a, C: ParseContext> {
    context: &'a C,
    depth: usize,
}
impl<C: ParseContext> SemanticVisitorMut for UnknownOutput<'_, C> {
    fn enter_query(&mut self) {
        self.depth += 1;
    }
    fn leave_query(&mut self) {
        self.depth -= 1;
    }
    fn output(&mut self, _name: &str, value: &mut SemScalarExpr) {
        if self.context.dialect() == Dialect::postgres()
            && self.depth == 1
            && SemScalarExpr::common_type_input(value) == Some(CommonType::unknown())
        {
            *value = SemScalarExpr::wrap_implicit_cast(&PgBuiltInType::text(), value);
        }
    }
}

impl MembershipExpr {
    pub(crate) const fn finish_inference(&mut self) {
        self.node = None;
    }
}

impl MembershipExpr {
    pub(super) fn finalize_comparisons(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.comparisons.finalize_bindings(context)?;
        self.update_comparison_nullability(context);
        Ok(())
    }

    pub(crate) fn finish_comparisons<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.comparisons.walk(visitor)
    }
}

crate::sem::definition::definition_struct!(MembershipExpr {
    plain: [negated],
    nested: [left, right],
    analysis: [
        binding,
        comparisons,
        types,
        invalid,
        comparison_not_null,
        node
    ],
});

crate::sem::definition::definition_enum!(MembershipOperands {
    plain: [],
    nested: [List, Query],
    transparent: [],
    unit: [],
});
