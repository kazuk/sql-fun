use crate::{
    ast::Dialect,
    names::OperatorName,
    sem::{
        AnalysisError, AnalysisProblem, ArithExpr, CommonType, InputTypeConstraint,
        ParameterConstraints, ParseContext, PgBuiltInType, ResolvedOperator, ResolvedTypes,
        SemScalarExpr, SemanticVisitor, SemanticVisitorMut, TypeReference,
        parameter_resolution::ParameterResolution,
        scalar_expr::SemScalarExprNode,
        traversal::{optional, visit_optional},
        with_stack,
    },
};

use std::collections::HashSet;

#[derive(PartialEq, Eq)]
enum SqliteCaseResult {
    NoValue,
    NullOnly,
    Other,
}

impl SqliteCaseResult {
    fn from_expression(result: &SemScalarExpr) -> Self {
        match result {
            SemScalarExpr::Raise(_) => Self::NoValue,
            SemScalarExpr::Case(value) if value.case_expr_type.is_none() => {
                with_stack(|| value.sqlite_result())
            }
            _ => Self::Other,
        }
    }
}

/// Builder for fully typed SQLite CASE; PostgreSQL uses ordered common types.
pub(crate) struct SqliteCaseBuilder {
    case_arg: Option<SemScalarExpr>,
    nullabilities: Vec<Option<bool>>,
    when_exprs: Vec<CaseWhen>,
    result_types: HashSet<TypeReference>,
    default_expr: Option<SemScalarExpr>,
}

impl SqliteCaseBuilder {
    pub(crate) fn new() -> Self {
        Self {
            case_arg: None,
            nullabilities: Default::default(),
            when_exprs: Default::default(),
            result_types: Default::default(),
            default_expr: None,
        }
    }

    fn collect_result(&mut self, result: &SemScalarExpr) {
        match SqliteCaseResult::from_expression(result) {
            SqliteCaseResult::NoValue => {}
            SqliteCaseResult::NullOnly => self.nullabilities.push(Some(false)),
            SqliteCaseResult::Other => {
                if let Some(result_type) = result.get_type() {
                    self.result_types.insert(result_type);
                }
                self.nullabilities.push(result.is_not_null());
            }
        }
    }
}

impl SqliteCaseBuilder {
    fn is_not_null(&self) -> Option<bool> {
        if self.nullabilities.is_empty() {
            None
        } else if self.nullabilities.iter().any(|n| n == &Some(false)) {
            Some(false)
        } else if self.nullabilities.iter().all(std::option::Option::is_some) {
            Some(true)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod test_sqlite_case_builder_is_not_null {
    use crate::sem::scalar_expr::case_expr::SqliteCaseBuilder;

    #[test]
    fn test_is_not_null_any_false() {
        let mut acontext = SqliteCaseBuilder::new();

        acontext.nullabilities = vec![Some(true), Some(false)];
        assert_eq!(Some(false), acontext.is_not_null());
    }

    #[test]
    fn test_is_not_null_all_some() {
        let mut acontext = SqliteCaseBuilder::new();

        acontext.nullabilities = vec![Some(true), Some(true)];
        assert_eq!(Some(true), acontext.is_not_null());
    }

    #[test]
    fn test_is_not_null_with_unknown() {
        let mut acontext = SqliteCaseBuilder::new();

        acontext.nullabilities = vec![Some(true), None];
        assert_eq!(None, acontext.is_not_null());
    }
}

/// An ordered CASE arm with its condition, result, and simple-CASE comparison.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CaseWhen {
    when_value: SemScalarExpr,
    result: SemScalarExpr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comparison: Option<SemScalarExpr>,
}

impl CaseWhen {
    /// Construct an arm before simple-CASE equality binding and type inference.
    pub const fn new(when_value: SemScalarExpr, result: SemScalarExpr) -> Self {
        Self {
            when_value,
            result,
            comparison: None,
        }
    }
}

/// case expression
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CaseExpr {
    arg_expr: Box<Option<SemScalarExpr>>,
    when_exprs: Vec<CaseWhen>,
    default_expr: Box<Option<SemScalarExpr>>,
    case_expr_type: Option<TypeReference>,
    is_not_null: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    types: Option<ResolvedTypes>,
    #[serde(skip)]
    node: Option<usize>,
    #[serde(skip)]
    condition_nodes: Vec<usize>,
}

impl CaseExpr {
    pub(super) fn postgres_strong_projection_name(&self) -> Option<String> {
        self.default_expr
            .as_ref()
            .as_ref()?
            .postgres_strong_projection_name()
    }

    /// create a instance
    #[must_use]
    pub const fn new(
        arg_expr: Box<Option<SemScalarExpr>>,
        when_exprs: Vec<CaseWhen>,
        default_expr: Box<Option<SemScalarExpr>>,
        case_expr_type: Option<TypeReference>,
        is_not_null: Option<bool>,
    ) -> Self {
        Self {
            arg_expr,
            when_exprs,
            default_expr,
            case_expr_type,
            is_not_null,
            types: None,
            node: None,
            condition_nodes: Vec::new(),
        }
    }
}

impl CaseExpr {
    fn sqlite_result(&self) -> SqliteCaseResult {
        let mut has_null = self.default_expr.is_none();
        let results = self
            .when_exprs
            .iter()
            .map(|arm| &arm.result)
            .chain(self.default_expr.iter());
        for result in results {
            match SqliteCaseResult::from_expression(result) {
                SqliteCaseResult::NoValue => {}
                SqliteCaseResult::NullOnly => has_null = true,
                SqliteCaseResult::Other => return SqliteCaseResult::Other,
            }
        }
        if has_null {
            SqliteCaseResult::NullOnly
        } else {
            SqliteCaseResult::NoValue
        }
    }
}

impl SemScalarExprNode for CaseExpr {
    fn get_type(&self) -> Option<TypeReference> {
        self.case_expr_type.clone()
    }

    fn is_not_null(&self) -> Option<bool> {
        self.is_not_null
    }
}

impl SqliteCaseBuilder {
    pub(crate) fn set_argument(&mut self, argument: &Option<SemScalarExpr>) {
        self.case_arg = argument.clone();
    }
    pub(crate) fn push_arm(&mut self, condition: &SemScalarExpr, result: &SemScalarExpr) {
        self.collect_result(result);
        self.when_exprs
            .push(CaseWhen::new(condition.clone(), result.clone()));
    }
    pub(crate) fn set_default(&mut self, value: &Option<SemScalarExpr>) {
        if let Some(value) = value {
            self.collect_result(value);
        } else if self
            .when_exprs
            .iter()
            .any(|arm| SqliteCaseResult::from_expression(&arm.result) != SqliteCaseResult::Other)
        {
            // With no ELSE, falling through a CASE still produces NULL.
            self.nullabilities.push(Some(false));
        }
        self.default_expr = value.clone();
    }
    pub(crate) fn finish(self) -> SemScalarExpr {
        let result_type = if self.result_types.len() == 1 {
            self.result_types.iter().next().cloned()
        } else {
            None
        };
        let nullable = self.is_not_null();
        let value = CaseExpr::new(
            Box::new(self.case_arg),
            self.when_exprs,
            Box::new(self.default_expr),
            result_type,
            nullable,
        );
        SemScalarExpr::case(&value)
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod test_sqlite_case_raise {
    use crate::{ast::Dialect, sem::PgBuiltInType, test_helpers};

    #[rstest::rstest]
    #[case("CASE WHEN NEW.id IS NULL THEN RAISE(IGNORE) ELSE 42 END", Some(true))]
    #[case("CASE WHEN NEW.id IS NULL THEN 42 ELSE RAISE(IGNORE) END", Some(true))]
    #[case(
        "CASE WHEN NEW.id IS NULL THEN 42 WHEN NEW.id IS NOT NULL THEN RAISE(IGNORE) END",
        Some(false)
    )]
    #[case(
        "CASE WHEN NEW.id IS NULL THEN RAISE(IGNORE) ELSE RAISE(IGNORE) END",
        None
    )]
    fn reports_only_value_producing_case_results(
        #[case] expression: &str,
        #[case] is_not_null: Option<bool>,
    ) -> testresult::TestResult {
        let sql =
            format!("CREATE TRIGGER audit AFTER INSERT ON items BEGIN SELECT {expression}; END");
        let mut context = test_helpers::trigger_catalog(Dialect::sqlite());
        let statement = test_helpers::trigger_resolve(&sql, &mut context)?;
        let command = &statement.trigger().unwrap().body().statements()[0];
        let expression = command
            .result_columns()
            .unwrap()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        assert_eq!(
            expression.get_type(),
            is_not_null.map(|_| PgBuiltInType::int4())
        );
        assert_eq!(expression.is_not_null(), is_not_null);
        Ok(())
    }

    #[rstest::rstest]
    #[case::all_raise("CASE WHEN NEW.id BETWEEN 1 AND 1 THEN RAISE(IGNORE) ELSE RAISE(IGNORE) END", true, &[Some(42)])]
    #[case::integer_else("CASE WHEN NEW.id BETWEEN 1 AND 1 THEN RAISE(IGNORE) ELSE 7 END", true, &[Some(42), Some(7)])]
    #[case::implicit_null("CASE WHEN NEW.id BETWEEN 1 AND 1 THEN RAISE(IGNORE) END", false, &[Some(42), None])]
    fn propagates_nested_raise_results(
        #[case] inner: &str,
        #[case] not_null: bool,
        #[case] expected: &[Option<i64>],
    ) -> testresult::TestResult {
        let expression = format!("CASE WHEN NEW.id THEN {inner} ELSE 42 END");
        let sql = format!(
            "CREATE TRIGGER audit BEFORE INSERT ON items BEGIN INSERT INTO other(id) VALUES({expression}); END"
        );
        let oracle = test_helpers::sqlite_oracle()?;
        oracle.execute_batch(&sql)?;
        oracle.execute("INSERT INTO items VALUES (0), (1), (2)", [])?;
        let mut query = oracle.prepare("SELECT id FROM other ORDER BY rowid")?;
        let values = query
            .query_map([], |row| row.get::<_, Option<i64>>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(values, expected);

        let sql =
            format!("CREATE TRIGGER audit BEFORE INSERT ON items BEGIN SELECT {expression}; END");
        let mut context = test_helpers::trigger_catalog(Dialect::sqlite());
        let statement = test_helpers::trigger_resolve(&sql, &mut context)?;
        assert_eq!(context.reported_problem_count(), 0);
        let command = &statement.trigger().unwrap().body().statements()[0];
        let expression = command
            .result_columns()
            .unwrap()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        assert_eq!(expression.get_type(), Some(PgBuiltInType::int4()));
        assert_eq!(expression.is_not_null(), Some(not_null));
        Ok(())
    }
}

impl CaseExpr {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        optional(&mut self.arg_expr, visitor)?;
        for arm in &mut self.when_exprs {
            if self.arg_expr.is_none() {
                visitor.boolean_input(&mut arm.when_value)?;
            }
            arm.walk(visitor)?;
        }
        optional(&mut self.default_expr, visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        visit_optional(&self.arg_expr, visitor)?;
        for arm in &self.when_exprs {
            arm.visit(visitor)?;
        }
        visit_optional(&self.default_expr, visitor)?;
        Ok(())
    }
}

impl CaseWhen {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.when_value.walk(visitor)?;
        self.result.walk(visitor)?;
        if let Some(comparison) = &mut self.comparison {
            visitor.boolean_input(comparison)?;
            comparison.walk(visitor)?;
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.when_value.visit(visitor)?;
        self.result.visit(visitor)?;
        if let Some(comparison) = &self.comparison {
            comparison.visit(visitor)?;
        }
        Ok(())
    }
}

impl CaseExpr {
    pub(crate) fn collect_constraints(
        &mut self,
        parameters: &mut ParameterResolution<'_>,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self.types.is_none()
            && self
                .arg_expr
                .as_ref()
                .as_ref()
                .is_some_and(|value| value.constraint_node().is_none())
            && self
                .default_expr
                .as_ref()
                .as_ref()
                .is_some_and(|value| value.constraint_node().is_none())
            && !self.when_exprs.iter().any(CaseWhen::has_constraints)
        {
            return Ok(());
        }
        // SQLite's heterogeneous CASE results do not impose PostgreSQL cast or
        // boolean requirements. Preserve its existing unresolved result metadata.
        if context.dialect() == Dialect::sqlite() {
            return Ok(());
        }
        if self
            .types
            .as_ref()
            .is_some_and(|types| types.admissible_types() == Some(&[]))
        {
            return Ok(());
        }
        for arm in &self.when_exprs {
            let condition = arm.comparison.as_ref().unwrap_or(&arm.when_value);
            self.condition_nodes
                .push(parameters.case_condition(context, condition));
        }
        let results = self.ordered_results();
        let (node, types) = parameters.unify_case_types(context, &results)?;
        self.node = Some(node);
        self.case_expr_type = types.single_type();
        Ok(())
    }

    pub(crate) const fn node(&self) -> Option<usize> {
        self.node
    }

    pub(crate) fn apply_constraints(
        &mut self,
        context: &mut impl ParseContext,
        constraints: &ParameterConstraints,
    ) -> Result<(), AnalysisError> {
        let Some(node) = self.node else {
            return Ok(());
        };
        let mut types = constraints.node_domain(node).clone();
        if self
            .condition_nodes
            .iter()
            .any(|node| constraints.node_domain(*node).admissible_types() == Some(&[]))
        {
            types = InputTypeConstraint::types([]);
        }
        self.case_expr_type = types.single_type();
        self.types = Some(types.into());
        if let Some(target) = &self.case_expr_type {
            let target = target.clone();
            self.coerce_results(context, &target)?;
        }
        for (arm, node) in self.when_exprs.iter_mut().zip(&self.condition_nodes) {
            if arm.comparison.is_none()
                && constraints.node_domain(*node).admissible_types() != Some(&[])
            {
                Self::coerce(context, &mut arm.when_value, &PgBuiltInType::bool())?;
            }
        }
        self.is_not_null = self.result_nullability();
        Ok(())
    }

    // PostgreSQL considers ELSE first; omission supplies unknown NULL.
    fn ordered_results(&self) -> Vec<SemScalarExpr> {
        let mut results = vec![
            self.default_expr
                .as_ref()
                .clone()
                .unwrap_or_else(crate::sem::ScalarConstExpr::null),
        ];
        for arm in &self.when_exprs {
            results.push(arm.result.clone());
        }
        results
    }

    fn coerce_results(
        &mut self,
        context: &mut impl ParseContext,
        target: &TypeReference,
    ) -> Result<(), AnalysisError> {
        for arm in &mut self.when_exprs {
            Self::coerce(context, &mut arm.result, target)?;
        }
        if let Some(otherwise) = self.default_expr.as_mut() {
            Self::coerce(context, otherwise, target)?;
        }
        Ok(())
    }

    fn coerce(
        context: &mut impl ParseContext,
        value: &mut SemScalarExpr,
        target: &TypeReference,
    ) -> Result<(), AnalysisError> {
        if value.get_type().as_ref() != Some(target)
            || SemScalarExpr::common_type_input(value) == Some(CommonType::unknown())
        {
            *value = SemScalarExpr::wrap_resolved_implicit_cast(context, target, value)?;
        }
        Ok(())
    }

    fn result_nullability(&self) -> Option<bool> {
        let Some(otherwise) = self.default_expr.as_ref() else {
            return Some(false);
        };
        if otherwise.is_not_null() == Some(false)
            || self
                .when_exprs
                .iter()
                .any(|arm| arm.result.is_not_null() == Some(false))
        {
            Some(false)
        } else if otherwise.is_not_null() == Some(true)
            && self
                .when_exprs
                .iter()
                .all(|arm| arm.result.is_not_null() == Some(true))
        {
            Some(true)
        } else {
            None
        }
    }

    pub(super) fn canonicalize_grouping_key(&mut self) {
        self.node = None;
        self.condition_nodes.clear();
    }

    /// Optional selector of a simple CASE; searched CASE has no selector.
    pub fn argument(&self) -> Option<&SemScalarExpr> {
        self.arg_expr.as_ref().as_ref()
    }

    /// Ordered WHEN conditions and THEN results, retaining inferred coercions.
    pub fn arms(&self) -> &[CaseWhen] {
        &self.when_exprs
    }

    /// Explicit ELSE expression. Absence retains SQL's implicit NULL result.
    pub fn otherwise(&self) -> Option<&SemScalarExpr> {
        self.default_expr.as_ref().as_ref()
    }
}

impl CaseWhen {
    const fn has_constraints(&self) -> bool {
        self.when_value.constraint_node().is_some() || self.result.constraint_node().is_some()
    }

    /// Analyzed WHEN operand (or predicate in a searched CASE).
    pub const fn condition(&self) -> &SemScalarExpr {
        &self.when_value
    }

    /// Analyzed THEN result, including its implicit coercion when determined.
    pub const fn result(&self) -> &SemScalarExpr {
        &self.result
    }

    /// Simple-CASE equality expression and its operator binding, if present.
    pub const fn comparison(&self) -> Option<&SemScalarExpr> {
        self.comparison.as_ref()
    }
}

impl CaseExpr {
    fn bind_comparisons(&mut self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        if context.dialect() != Dialect::postgres() {
            return Ok(());
        }
        let Some(argument) = self.arg_expr.as_ref() else {
            return Ok(());
        };
        for arm in &mut self.when_exprs {
            let name = OperatorName::from_parts(None, "=");
            let binding = ResolvedOperator::resolve(context, &name, true, true);
            let (mut comparison, _) = ArithExpr::build_op(
                context,
                &name,
                Some(argument.clone()),
                Some(arm.when_value.clone()),
            )?;
            comparison.set_operator_binding(binding);
            arm.comparison = Some(comparison);
        }
        Ok(())
    }

    fn sqlite_has_untyped_inputs(
        argument: &Option<SemScalarExpr>,
        arms: &[(SemScalarExpr, SemScalarExpr)],
        otherwise: &Option<SemScalarExpr>,
    ) -> bool {
        let unknown = |value: &SemScalarExpr| value.get_type().is_none();
        let untyped_result = |value: &SemScalarExpr| {
            unknown(value) && SqliteCaseResult::from_expression(value) == SqliteCaseResult::Other
        };
        argument.as_ref().is_some_and(unknown)
            || otherwise.as_ref().is_some_and(untyped_result)
            || arms
                .iter()
                .any(|(condition, result)| unknown(condition) || untyped_result(result))
    }

    // SQLite's fully typed expressions retain their dialect-specific resolver.
    pub(crate) fn resolve_postgres_or_untyped(
        context: &mut impl ParseContext,
        argument: &Option<SemScalarExpr>,
        arms: &[(SemScalarExpr, SemScalarExpr)],
        otherwise: &Option<SemScalarExpr>,
    ) -> Result<Option<SemScalarExpr>, AnalysisError> {
        if context.dialect() != Dialect::postgres()
            && !Self::sqlite_has_untyped_inputs(argument, arms, otherwise)
        {
            return Ok(None);
        }
        let mut when_exprs = Vec::new();
        for (condition, result) in arms {
            when_exprs.push(CaseWhen::new(condition.clone(), result.clone()));
        }
        let mut value = Self::new(
            Box::new(argument.clone()),
            when_exprs,
            Box::new(otherwise.clone()),
            None,
            None,
        );
        value.bind_comparisons(context)?;
        value.types = Some(ResolvedTypes::any());
        if context.dialect() == Dialect::postgres() {
            // Eager typing keeps the result available to enclosing resolvers.
            // Parameter-dependent errors retain the existing graph diagnostic.
            let pending = |value: &SemScalarExpr| {
                SemScalarExpr::common_type_input(value).is_none()
                    || value.constraint_node().is_some()
            };
            let dependent = argument.as_ref().is_some_and(pending)
                || otherwise
                    .as_ref()
                    .is_some_and(|value| value.constraint_node().is_some())
                || value
                    .when_exprs
                    .iter()
                    .any(|arm| pending(&arm.when_value) || arm.result.constraint_node().is_some());
            let results = value.ordered_results();
            let inputs: Option<Vec<_>> = results
                .iter()
                .map(SemScalarExpr::common_type_input)
                .collect();
            if let Some(inputs) = inputs {
                match CommonType::select_common_type(context, &inputs) {
                    Ok(target) => {
                        value.case_expr_type = Some(target.clone());
                        value.types = if dependent {
                            Some(ResolvedTypes::exact(&target))
                        } else {
                            None
                        };
                        value.coerce_results(context, &target)?;
                    }
                    Err(_) if !dependent => {
                        context.report_analysis_problem(
                            AnalysisProblem::incompatible_case_values(inputs.iter()),
                        )?;
                        value.types = Some(ResolvedTypes::types([]));
                    }
                    Err(_) => {}
                }
            }
        }
        value.is_not_null = value.result_nullability();
        Ok(Some(SemScalarExpr::case(&value)))
    }
}

impl CaseExpr {
    pub(crate) fn finish_inference(&mut self) {
        self.node = None;
        self.condition_nodes.clear();
    }
}

crate::sem::definition::definition_struct!(CaseWhen {
    plain: [],
    nested: [when_value, result],
    analysis: [comparison],
});

crate::sem::definition::definition_struct!(CaseExpr {
    plain: [],
    nested: [arg_expr, when_exprs, default_expr],
    analysis: [case_expr_type, is_not_null, types, node, condition_nodes],
});
