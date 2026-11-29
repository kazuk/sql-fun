//! Result metadata and resolved children of SQL document expressions.

use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

use crate::context::ParseContext;
use crate::sem::{
    AnalysisError, AnalysisProblem, FunctionModifiers, SemScalarExpr, TypeReference,
    traversal::{SemanticVisitor, SemanticVisitorMut},
};

/// A scalar SQL/JSON or SQL/XML operation.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocumentScalarExpr {
    name: String,
    arguments: Vec<SemScalarExpr>,
    options: Vec<String>,
    result_type: Option<TypeReference>,
    nullability: Option<bool>,
    modifiers: Option<FunctionModifiers>,
}

impl DocumentScalarExpr {
    pub(crate) fn new(
        name: &str,
        arguments: Vec<SemScalarExpr>,
        options: Vec<String>,
        result_type: Option<TypeReference>,
        nullability: Option<bool>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            arguments,
            options,
            result_type,
            nullability,
            modifiers: None,
        }
    }

    pub(crate) fn with_modifiers(mut self, modifiers: FunctionModifiers) -> Self {
        self.modifiers = Some(modifiers);
        self
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn get_type(&self) -> Option<TypeReference> {
        self.result_type.clone()
    }

    pub(super) const fn is_not_null(&self) -> Option<bool> {
        self.nullability
    }

    pub(super) fn canonicalize_grouping_key(&mut self) {
        for argument in &mut self.arguments {
            argument.canonicalize_grouping_key();
        }
    }

    pub(super) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for argument in &mut self.arguments {
            argument.walk(visitor)?;
        }
        if let Some(modifiers) = &mut self.modifiers {
            modifiers.walk(visitor)?;
        }
        Ok(())
    }

    pub(super) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(result_type) = &self.result_type {
            visitor.schema_type(result_type)?;
        }
        for argument in &self.arguments {
            argument.visit(visitor)?;
        }
        if let Some(modifiers) = &self.modifiers {
            modifiers.visit(visitor)?;
        }
        Ok(())
    }
}

impl DocumentScalarExpr {
    pub(crate) fn validate_json_default(
        expression: &SemScalarExpr,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut value = expression;
        loop {
            match value {
                SemScalarExpr::Const(_) | SemScalarExpr::Arith(_) | SemScalarExpr::FuncCall(_) => {
                    return expression.visit(&mut JsonDefaultScope {
                        context,
                        query_depth: 0,
                    });
                }
                SemScalarExpr::TypeCast(cast) => value = cast.projection_operand().0,
                SemScalarExpr::ImplicitCast(cast) => value = cast.projection_operand().0,
                SemScalarExpr::Collate(collation) => value = collation.argument(),
                _ => {
                    return context.report_analysis_problem(AnalysisProblem::query(
                        QueryProblem::InvalidDocument(DocumentProblem::DefaultExpression),
                    ));
                }
            }
        }
    }
}

struct JsonDefaultScope<'a, T> {
    context: &'a mut T,
    query_depth: usize,
}

impl<T: ParseContext> SemanticVisitor for JsonDefaultScope<'_, T> {
    fn enter_query(&mut self) {
        self.query_depth += 1;
    }

    fn leave_query(&mut self) {
        self.query_depth -= 1;
    }

    fn enter_expression(&mut self, expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        if self.query_depth > 0 {
            return Ok(());
        }
        match expression {
            SemScalarExpr::ColumnRef(_)
            | SemScalarExpr::WholeRow(_)
            | SemScalarExpr::SourceColumn(_) => {
                self.context.report_analysis_problem(AnalysisProblem::query(
                    QueryProblem::InvalidDocument(DocumentProblem::DefaultColumn),
                ))
            }
            SemScalarExpr::FuncCall(function)
                if self.context.is_aggregate_impl(function.name())
                    || function.modifiers().over().is_some()
                    || function.returns_set(&*self.context) == Some(true) =>
            {
                self.context.report_analysis_problem(AnalysisProblem::query(
                    QueryProblem::InvalidDocument(DocumentProblem::DefaultFunction),
                ))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod test_document_child_bindings {
    use crate::{
        ast::Dialect,
        sem::SemScalarExpr,
        test_helpers::query::{expression, resolve},
    };

    #[test]
    fn constructor_preserves_bound_operands_and_options_after_serialization()
    -> testresult::TestResult {
        let (query, context) = resolve(
            "SELECT JSON_OBJECT('key' VALUE source.n ABSENT ON NULL) FROM (SELECT 1 AS n) source",
            Dialect::postgres(),
            true,
        )?;
        assert_eq!(
            context.reported_problem_count(),
            0,
            "{:?}",
            context.reported_problems()
        );
        let value = expression(&query);
        let SemScalarExpr::Document(document) = value else {
            panic!("expected resolved document constructor");
        };
        assert_eq!(document.arguments[1].get_column_name(), "n");
        assert!(document.arguments[1].constraint_binding().is_some());
        assert_eq!(document.options[0], "true");
        let encoded = serde_json::to_string(value)?;
        assert_eq!(serde_json::from_str::<SemScalarExpr>(&encoded)?, *value);
        Ok(())
    }
}
