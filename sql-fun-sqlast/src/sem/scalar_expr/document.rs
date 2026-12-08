//! Result metadata and resolved children of SQL document expressions.

use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

use crate::sem::{
    AnalysisError, AnalysisProblem, FunctionModifiers, SemScalarExpr, TypeReference,
    traversal::{SemanticVisitor, SemanticVisitorMut},
};
use crate::{
    ast::document::{
        JsonBehaviorType, JsonEncoding, JsonFormatType, JsonQuotes, JsonValueType, JsonWrapper,
        XmlExprOp, XmlOptionType,
    },
    context::ParseContext,
};

/// Format and encoding as written on an input or output clause.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DocumentFormat {
    format: JsonFormatType,
    encoding: JsonEncoding,
}

impl DocumentFormat {
    pub(crate) const fn new(format: JsonFormatType, encoding: JsonEncoding) -> Self {
        Self { format, encoding }
    }
}

/// An option with explicit references into the analyzed operand list.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum DocumentOption {
    AbsentOnNull(bool),
    UniqueKeys(bool),
    JsonPredicate(JsonValueType),
    InputFormat(FormattedOperand),
    OutputFormat(DocumentFormat),
    JsonKey(JsonKeyOperands),
    ArrayQuery(usize),
    Path(JsonPathOperands),
    Passing(PassingOperand),
    OnEmpty(JsonFallback),
    OnError(JsonFallback),
    Wrapper(JsonWrapper),
    Quotes(JsonQuotes),
    XmlOperation(XmlExprOp),
    XmlMode(XmlOptionType),
    XmlIndent(bool),
    XmlName(String),
    XmlNamedOperand(NamedXmlOperand),
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FormattedOperand {
    operand: usize,
    format: DocumentFormat,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct JsonKeyOperands {
    key: usize,
    value: usize,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct JsonPathOperands {
    item: usize,
    path: usize,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PassingOperand {
    name: String,
    operand: usize,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct JsonFallback {
    behavior: JsonBehaviorType,
    default: Option<usize>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct NamedXmlOperand {
    name: Option<String>,
    operand: usize,
}

impl DocumentOption {
    pub(crate) const fn input_format(operand: usize, format: DocumentFormat) -> Self {
        Self::InputFormat(FormattedOperand { operand, format })
    }

    pub(crate) const fn json_key(key: usize, value: usize) -> Self {
        Self::JsonKey(JsonKeyOperands { key, value })
    }

    pub(crate) const fn path(item: usize, path: usize) -> Self {
        Self::Path(JsonPathOperands { item, path })
    }

    pub(crate) const fn passing(name: String, operand: usize) -> Self {
        Self::Passing(PassingOperand { name, operand })
    }

    pub(crate) const fn on_empty(behavior: JsonBehaviorType, default: Option<usize>) -> Self {
        Self::OnEmpty(JsonFallback { behavior, default })
    }

    pub(crate) const fn on_error(behavior: JsonBehaviorType, default: Option<usize>) -> Self {
        Self::OnError(JsonFallback { behavior, default })
    }

    pub(crate) const fn xml_named_operand(name: Option<String>, operand: usize) -> Self {
        Self::XmlNamedOperand(NamedXmlOperand { name, operand })
    }
}

/// A scalar SQL/JSON or SQL/XML operation.
///
/// The serialized options identify named and formatted operands by index in
/// `arguments`. Semantic visitors replace operands in place, so these
/// references remain stable across analysis passes.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocumentScalarExpr {
    name: String,
    arguments: Vec<SemScalarExpr>,
    options: Vec<DocumentOption>,
    result_type: Option<TypeReference>,
    nullability: Option<bool>,
    modifiers: Option<FunctionModifiers>,
}

#[cfg(test)]
impl DocumentScalarExpr {
    pub(crate) fn options(&self) -> &[DocumentOption] {
        &self.options
    }
}

impl DocumentScalarExpr {
    pub(crate) fn new(
        name: &str,
        arguments: Vec<SemScalarExpr>,
        options: Vec<DocumentOption>,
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
        ast::{
            Dialect,
            document::{JsonBehaviorType, JsonEncoding, JsonFormatType},
        },
        sem::{DocumentFormat, DocumentOption, SemScalarExpr},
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
        assert_eq!(document.options[0], DocumentOption::AbsentOnNull(true));
        let encoded = serde_json::to_string(value)?;
        assert_eq!(serde_json::from_str::<SemScalarExpr>(&encoded)?, *value);
        Ok(())
    }

    #[test]
    fn path_operands_keep_clause_roles_after_serialization() -> testresult::TestResult {
        let (query, context) = resolve(
            "SELECT JSON_QUERY(JSON_ARRAY() FORMAT JSON, NULL PASSING 1 AS probe DEFAULT NULL ON EMPTY ERROR ON ERROR)",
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
        let encoded = serde_json::to_string(value)?;
        let SemScalarExpr::Document(document) = serde_json::from_str(&encoded)? else {
            panic!("expected resolved JSON path operation");
        };
        assert_eq!(document.arguments.len(), 4);
        assert!(document.options.contains(&DocumentOption::path(0, 1)));
        assert!(document.options.contains(&DocumentOption::input_format(
            0,
            DocumentFormat {
                format: JsonFormatType::Json,
                encoding: JsonEncoding::Default
            }
        )));
        assert!(
            document
                .options
                .contains(&DocumentOption::passing("probe".to_owned(), 2))
        );
        assert!(document.options.contains(&DocumentOption::on_empty(
            JsonBehaviorType::Default,
            Some(3)
        )));
        assert!(
            document
                .options
                .contains(&DocumentOption::on_error(JsonBehaviorType::Error, None))
        );
        Ok(())
    }
}

crate::sem::definition::definition_struct!(DocumentScalarExpr {
    plain: [name, options],
    nested: [arguments, modifiers],
    analysis: [result_type, nullability],
});
