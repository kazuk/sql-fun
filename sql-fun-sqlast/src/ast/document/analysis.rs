//! Interprets document syntax using the scalar resolver and its lexical scope.

mod json_table;
mod xml_table;
use crate::sem::cast_resolution::CastResolution;
use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

use crate::{
    ast::{
        Expr, TypeName,
        document::{
            DocumentExpr, JsonAggregate, JsonArray, JsonArrayAggregate, JsonArrayQuery,
            JsonBehavior, JsonBehaviorType, JsonEncoding, JsonExprOp, JsonFormat, JsonFormatType,
            JsonFunction, JsonKeyValue, JsonObject, JsonObjectAggregate, JsonOutput, JsonParse,
            JsonPredicate, JsonQuotes, JsonScalar, JsonSerialize, JsonValue, JsonWrapper, Xml,
            XmlExprOp, XmlSerialize,
        },
    },
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, CommonType, DocumentFormat, DocumentOption,
        DocumentScalarExpr, FunctionModifiers, PgBuiltInType, ReferenceCapture,
        ScalarAnalysisContext, SelectStatement, SemScalarExpr, TypeReference,
    },
};

impl DocumentExpr {
    pub(crate) fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let value = match self {
            Self::JsonFunction(value) => value.analyze(context, scope),
            Self::JsonArrayAggregate(value) => value.analyze(context, scope),
            Self::JsonObjectAggregate(value) => value.analyze(context, scope),
            Self::JsonPredicate(value) => value.analyze(context, scope),
            Self::JsonParse(value) => value.analyze(context, scope),
            Self::JsonScalar(value) => value.analyze(context, scope),
            Self::JsonSerialize(value) => value.analyze(context, scope),
            Self::JsonObject(value) => value.analyze(context, scope),
            Self::JsonArray(value) => value.analyze(context, scope),
            Self::JsonArrayQuery(value) => value.analyze(context, scope),
            Self::Xml(value) => value.analyze(context, scope),
            Self::XmlSerialize(value) => value.analyze(context, scope),
            Self::MultiAssignment(_) => unsupported_scalar_document(),
        }?;
        Ok(SemScalarExpr::Document(Box::new(value)))
    }
}

fn unsupported_scalar_document() -> Result<DocumentScalarExpr, AnalysisError> {
    AnalysisError::raise_unexpected_input("unsupported raw scalar expression")
}

fn xml_type() -> TypeReference {
    TypeReference::from_full_name(FullName::with_schema("pg_catalog", "xml"))
}

fn resolve_argument(
    expr: &Expr,
    expected: Option<&TypeReference>,
    context: &mut impl ParseContext,
    scope: &ScalarAnalysisContext<'_>,
) -> Result<SemScalarExpr, AnalysisError> {
    let mut argument = SemScalarExpr::from_ast_scalar_in(expr, context, scope)?;
    if let Some(expected) = expected {
        if matches!(&argument, SemScalarExpr::FuncCall(call) if call.returns_set(context) == Some(true))
        {
            context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::InvalidDocument(DocumentProblem::XmlSetOperand),
            ))?;
        }
        if matches!(argument, SemScalarExpr::Param(_)) && argument.get_type().is_none() {
            argument = SemScalarExpr::explicit_cast(&argument, expected);
        } else if let Some(source) = argument.common_type_input()
            && &source != expected
        {
            let conversion = context.get_assignment_cast(&source, expected);
            if source == CommonType::unknown() || conversion.is_some() {
                argument = SemScalarExpr::implicit_cast_with_conversion(
                    context,
                    expected,
                    &argument,
                    conversion.as_ref(),
                )?;
            } else {
                context.report_analysis_problem(AnalysisProblem::query(
                    QueryProblem::InvalidDocument(DocumentProblem::XmlOperandType),
                ))?;
            }
        }
    }
    Ok(argument)
}

fn convert_explicit(
    value: SemScalarExpr,
    target: &TypeReference,
    context: &mut impl ParseContext,
) -> Result<SemScalarExpr, AnalysisError> {
    let mut conversion = None;
    if let Some(source) = value.get_type()
        && !source.same_catalog_type(target, context)
    {
        conversion = context.get_explicit_cast(&source, target);
        if conversion.is_none() {
            context.report_analysis_problem(AnalysisProblem::explicit_cast_not_defined(
                source.diagnostic_type(context),
                target.diagnostic_type(context),
            ))?;
        }
    }
    Ok(SemScalarExpr::explicit_cast_with_conversion_routine(
        &value,
        target,
        conversion.as_ref(),
    ))
}

fn resolve_type(
    type_name: &TypeName,
    context: &mut impl ParseContext,
) -> Result<Option<TypeReference>, AnalysisError> {
    let requested = TypeReference::from_ast(type_name)?;
    let resolved = context.canonicalize_type_ref(&requested);
    if resolved.is_none() {
        context.report_analysis_problem(AnalysisProblem::parameter_constraint(&format!(
            "document result type {requested} not found"
        )))?;
    }
    Ok(resolved)
}

impl Xml {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let xml = xml_type();
        let text = PgBuiltInType::text();
        let boolean = PgBuiltInType::bool();
        let integer = PgBuiltInType::int4();
        let (name, result_type) = match self.op {
            XmlExprOp::Xmlconcat => ("xmlconcat", xml.clone()),
            XmlExprOp::Xmlelement => ("xmlelement", xml.clone()),
            XmlExprOp::Xmlforest => ("xmlforest", xml.clone()),
            XmlExprOp::Xmlparse => ("xmlparse", xml.clone()),
            XmlExprOp::Xmlpi => ("xmlpi", xml.clone()),
            XmlExprOp::Xmlroot => ("xmlroot", xml.clone()),
            XmlExprOp::Document => ("", PgBuiltInType::bool()),
            XmlExprOp::Xmlserialize => {
                return AnalysisError::raise_unexpected_input("expected XMLSERIALIZE syntax");
            }
        };
        let mut arguments = Vec::new();
        let mut options = vec![
            DocumentOption::XmlOperation(self.op),
            DocumentOption::XmlMode(self.xmloption),
            DocumentOption::XmlIndent(self.indent),
        ];
        if !self.name.is_empty() {
            options.push(DocumentOption::XmlName(self.name.clone()));
        }
        for target in &self.named_args {
            let argument = resolve_argument(target.expression(), None, context, scope)?;
            let alias = if let Some(alias) = target.alias() {
                Some(alias.clone())
            } else if matches!(argument, SemScalarExpr::ColumnRef(_)) {
                Some(argument.get_column_name())
            } else {
                context.report_analysis_problem(AnalysisProblem::query(
                    QueryProblem::InvalidDocument(DocumentProblem::UnnamedXmlMember),
                ))?;
                None
            };
            options.push(DocumentOption::xml_named_operand(alias, arguments.len()));
            arguments.push(argument);
        }
        for (index, expr) in self.args.iter().enumerate() {
            let expected = match (self.op, index) {
                (XmlExprOp::Xmlconcat, _) | (XmlExprOp::Xmlroot | XmlExprOp::Document, 0) => {
                    Some(&xml)
                }
                (XmlExprOp::Xmlparse | XmlExprOp::Xmlpi, 0) | (XmlExprOp::Xmlroot, 1) => {
                    Some(&text)
                }
                (XmlExprOp::Xmlparse, 1) => Some(&boolean),
                (XmlExprOp::Xmlroot, 2) => Some(&integer),
                _ => None,
            };
            arguments.push(resolve_argument(expr, expected, context, scope)?);
        }
        let not_null = self.result_nullability(&arguments);
        Ok(DocumentScalarExpr::new(
            name,
            arguments,
            options,
            Some(result_type),
            not_null,
        ))
    }
}

#[cfg(test)]
mod test_xml_analysis {
    use crate::{
        ast::document::XmlExprOp, sem::DocumentOption, test_helpers::query::document_expression,
    };

    #[rstest::rstest]
    #[case("SELECT XMLFOREST(1 AS first, NULL AS second)", XmlExprOp::Xmlforest)]
    #[case(
        "SELECT XMLELEMENT(NAME item, XMLATTRIBUTES(1 AS first, NULL AS second), 'body')",
        XmlExprOp::Xmlelement
    )]
    fn retains_named_members_in_operand_order(
        #[case] sql: &str,
        #[case] operation: XmlExprOp,
    ) -> testresult::TestResult {
        let document = document_expression(sql)?;
        assert!(
            document
                .options()
                .contains(&DocumentOption::XmlOperation(operation))
        );
        assert!(document.options().ends_with(&[
            DocumentOption::xml_named_operand(Some("first".to_owned()), 0),
            DocumentOption::xml_named_operand(Some("second".to_owned()), 1),
        ]));
        Ok(())
    }
}

impl Xml {
    fn result_nullability(&self, arguments: &[SemScalarExpr]) -> Option<bool> {
        match self.op {
            XmlExprOp::Xmlelement => Some(true),
            XmlExprOp::Xmlconcat | XmlExprOp::Xmlforest => Some(has_not_null_operand(arguments)),
            XmlExprOp::Xmlpi if arguments.is_empty() => Some(true),
            _ => first_operand_nullability(arguments),
        }
    }
}

fn has_not_null_operand(arguments: &[SemScalarExpr]) -> bool {
    arguments
        .iter()
        .any(|argument| argument.is_not_null() == Some(true))
}

fn first_operand_nullability(arguments: &[SemScalarExpr]) -> Option<bool> {
    if let Some(argument) = arguments.first() {
        argument.is_not_null()
    } else {
        None
    }
}

impl XmlSerialize {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let argument = resolve_argument(&self.expr, Some(&xml_type()), context, scope)?;
        let target = resolve_type(&self.type_name, context)?;
        if let Some(target) = &target {
            let text = PgBuiltInType::text();
            if &text != target && context.get_implicit_cast(&text, target).is_none() {
                context.report_analysis_problem(AnalysisProblem::implicit_cast_not_found(
                    &text, target,
                ))?;
            }
        }
        let not_null = argument.is_not_null();
        Ok(DocumentScalarExpr::new(
            "xmlserialize",
            vec![argument],
            vec![
                DocumentOption::XmlMode(self.xmloption),
                DocumentOption::XmlIndent(self.indent),
            ],
            target,
            not_null,
        ))
    }
}

#[cfg(test)]
mod test_xml_serialize {
    use crate::{
        ast::document::XmlOptionType, sem::DocumentOption, test_helpers::query::document_expression,
    };

    #[test]
    fn retains_content_mode_and_indent() -> testresult::TestResult {
        let document = document_expression(
            "SELECT XMLSERIALIZE(CONTENT XMLELEMENT(NAME item) AS text INDENT)",
        )?;
        assert_eq!(
            document.options(),
            &[
                DocumentOption::XmlMode(XmlOptionType::Content),
                DocumentOption::XmlIndent(true)
            ],
        );
        Ok(())
    }
}

fn pg_type(local: &str) -> TypeReference {
    TypeReference::from_full_name(FullName::with_schema("pg_catalog", local))
}

fn json_result(
    name: &str,
    arguments: Vec<SemScalarExpr>,
    mut options: Vec<DocumentOption>,
    output: Option<&JsonOutput>,
    default_type: &str,
    not_null: Option<bool>,
    context: &mut impl ParseContext,
) -> Result<DocumentScalarExpr, AnalysisError> {
    let default_type = if matches!(
        name,
        "json_object" | "json_array" | "json_objectagg" | "json_arrayagg"
    ) && arguments.iter().any(|operand| {
        operand
            .get_type()
            .is_some_and(|ty| ty.same_catalog_type(&pg_type("jsonb"), context))
    }) {
        "jsonb"
    } else {
        default_type
    };
    let (target, format) = resolve_json_output(output, default_type, context)?;
    if let Some(target) = &target {
        let base = CommonType::base_type(context, target);
        let valid = match name {
            "json" | "json_scalar" => is_json_type(target, context),
            "json_serialize" => is_json_text(&base, context),
            _ => is_json_text(&base, context) || is_json_type(&base, context),
        };
        if !name.is_empty() && !valid {
            let problem = if matches!(name, "json" | "json_scalar") {
                AnalysisProblem::query(QueryProblem::InvalidDocument(
                    DocumentProblem::ReturningJsonType,
                ))
            } else {
                AnalysisProblem::explicit_cast_not_defined(&pg_type(default_type), target)
            };
            context.report_analysis_problem(problem)?;
        }
    }
    if let Some(format) = format {
        if let Some(target) = &target {
            format.validate_output(target, context)?;
        }
        options.push(DocumentOption::OutputFormat(format.semantic()));
    }
    Ok(DocumentScalarExpr::new(
        name, arguments, options, target, not_null,
    ))
}

#[cfg(test)]
mod test_json_conversion_returning_type {
    use crate::{
        ast::{
            Name, TypeName,
            document::{
                JsonOutput,
                analysis::{json_result, pg_type},
            },
        },
        test_helpers::query::catalog,
    };

    #[rstest::rstest]
    #[case("json", "bytea")]
    #[case("json_scalar", "text")]
    fn incompatible_target_is_reported_for_retained_syntax(
        #[case] operation: &str,
        #[case] target: &str,
    ) -> testresult::TestResult {
        let mut context = catalog();
        let target = pg_type(target);
        context.setup_type(target.clone());
        let output = JsonOutput {
            type_name: Some(TypeName::projection(
                &Name::from_full_name(target.full_name().unwrap()),
                false,
            )),
            returning: None,
        };
        json_result(
            operation,
            Vec::new(),
            Vec::new(),
            Some(&output),
            "json",
            None,
            &mut context,
        )?;
        assert!(context.has_reported_problem("query_invalid_document"));
        Ok(())
    }
}

fn resolve_json_output<'a>(
    output: Option<&'a JsonOutput>,
    default_type: &str,
    context: &mut impl ParseContext,
) -> Result<(Option<TypeReference>, Option<&'a JsonFormat>), AnalysisError> {
    let target = if let Some(output) = output
        && let Some(target) = &output.type_name
    {
        resolve_type(target, context)?
    } else {
        Some(pg_type(default_type))
    };
    let format = if let Some(output) = output
        && let Some(returning) = &output.returning
    {
        returning.format.as_ref()
    } else {
        None
    };
    Ok((target, format))
}

fn is_json_type(value: &TypeReference, context: &impl ParseContext) -> bool {
    ["json", "jsonb"]
        .iter()
        .any(|name| value.same_catalog_type(&pg_type(name), context))
}

fn is_json_text(value: &TypeReference, context: &impl ParseContext) -> bool {
    if value.is_array() == Some(true) {
        return false;
    }
    if value.same_catalog_type(&pg_type("bytea"), context) {
        return true;
    }
    if let Some(owned) = value.type_definition() {
        return owned
            .category(context)
            .is_some_and(|category| category.code() == 'S');
    }
    if let Some(definition) = value.definition_from_catalog(context)
        && let Some(category) = definition.category(context)
    {
        return category.code() == 'S';
    }
    false
}

fn validate_json_input(
    input: Option<TypeReference>,
    context: &mut impl ParseContext,
) -> Result<(), AnalysisError> {
    if let Some(input) = input {
        let base = CommonType::base_type(context, &input);
        if !is_json_type(&base, context) && !is_json_text(&base, context) {
            context.report_analysis_problem(AnalysisProblem::explicit_cast_not_defined(
                input.diagnostic_type(context),
                &pg_type("json"),
            ))?;
        }
    }
    Ok(())
}

impl JsonFormat {
    const fn is_explicit(&self) -> bool {
        !matches!(self.format_type, JsonFormatType::Default)
            || !matches!(self.encoding, JsonEncoding::Default)
    }
}

impl JsonFormat {
    const fn semantic(&self) -> DocumentFormat {
        DocumentFormat::new(self.format_type, self.encoding)
    }
}

impl JsonFormat {
    fn record_input(&self, operand: usize, options: &mut Vec<DocumentOption>) {
        options.push(DocumentOption::input_format(operand, self.semantic()));
    }
}

#[cfg(test)]
mod test_record_json_input_format {
    use crate::{
        ast::document::{JsonEncoding, JsonFormat, JsonFormatType},
        sem::{DocumentFormat, DocumentOption},
    };

    #[test]
    fn preserves_the_format_and_encoding_at_the_supplied_operand() {
        let format = JsonFormat {
            format_type: JsonFormatType::Json,
            encoding: JsonEncoding::Utf8,
            location: None,
        };
        let mut options = vec![DocumentOption::AbsentOnNull(true)];

        format.record_input(2, &mut options);

        assert_eq!(
            options,
            [
                DocumentOption::AbsentOnNull(true),
                DocumentOption::input_format(
                    2,
                    DocumentFormat::new(JsonFormatType::Json, JsonEncoding::Utf8),
                ),
            ],
        );
    }
}

impl JsonFormat {
    fn validate_output(
        &self,
        target: &TypeReference,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if !matches!(self.encoding, JsonEncoding::Default)
            && !target.same_catalog_type(&pg_type("bytea"), context)
        {
            return context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::InvalidDocument(DocumentProblem::OutputEncodingType),
            ));
        }
        if matches!(self.encoding, JsonEncoding::Utf16 | JsonEncoding::Utf32) {
            return context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::InvalidDocument(DocumentProblem::UnsupportedOutputEncoding),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_json_output_encoding {
    use crate::{
        ast::document::{JsonEncoding, JsonFormat, JsonFormatType, analysis::pg_type},
        test_helpers::query::catalog,
    };
    use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

    #[rstest::rstest]
    #[case(JsonEncoding::Default, "text", None)]
    #[case(JsonEncoding::Utf8, "bytea", None)]
    #[case(JsonEncoding::Utf8, "text", Some(DocumentProblem::OutputEncodingType))]
    #[case(
        JsonEncoding::Utf16,
        "bytea",
        Some(DocumentProblem::UnsupportedOutputEncoding)
    )]
    fn checks_encoding_against_the_result_type(
        #[case] encoding: JsonEncoding,
        #[case] target: &str,
        #[case] expected: Option<DocumentProblem>,
    ) -> testresult::TestResult {
        let format = JsonFormat {
            format_type: JsonFormatType::Json,
            encoding,
            location: None,
        };
        let mut context = catalog();

        format.validate_output(&pg_type(target), &mut context)?;
        let expected = expected.map(QueryProblem::InvalidDocument);
        let problems = context.reported_problems();
        assert_eq!(problems.len(), usize::from(expected.is_some()));
        if let Some(expected) = expected {
            assert_eq!(problems[0].query_problem(), Some(&expected));
        }
        Ok(())
    }
}

impl JsonFormat {
    fn validate_input(
        &self,
        input: Option<&TypeReference>,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if !matches!(self.encoding, JsonEncoding::Default)
            && let Some(source) = input
            && !CommonType::base_type(context, source).same_catalog_type(&pg_type("bytea"), context)
        {
            return context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::InvalidDocument(DocumentProblem::InputEncodingType),
            ));
        }
        Ok(())
    }
}

impl JsonValue {
    fn analyze_path_input(
        &self,
        options: &mut Vec<DocumentOption>,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let item = self.analyze_document(options, context, scope)?;
        if self
            .format
            .as_ref()
            .is_none_or(|format| !format.is_explicit())
            && let Some(input) = item.get_type()
            && CommonType::base_type(context, &input).same_catalog_type(&pg_type("bytea"), context)
        {
            context.report_analysis_problem(AnalysisProblem::explicit_cast_not_defined(
                input.diagnostic_type(context),
                &pg_type("jsonb"),
            ))?;
        }
        Ok(item)
    }
}

impl JsonValue {
    fn analyze_document(
        &self,
        options: &mut Vec<DocumentOption>,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let argument = self.analyze(0, options, context, scope)?;
        if self
            .format
            .as_ref()
            .is_none_or(|format| !format.is_explicit())
        {
            validate_json_input(argument.get_type(), context)?;
        }
        Ok(argument)
    }
}

impl JsonValue {
    fn analyze(
        &self,
        operand: usize,
        options: &mut Vec<DocumentOption>,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let argument = resolve_argument(&self.raw_expr, None, context, scope)?;
        if let Some(format) = &self.format {
            format.record_input(operand, options);
            if format.is_explicit() {
                format.validate_input(argument.get_type().as_ref(), context)?;
                validate_json_input(argument.get_type(), context)?;
            }
        }
        Ok(argument)
    }
}

impl JsonKeyValue {
    fn analyze(
        &self,
        arguments: &mut Vec<SemScalarExpr>,
        options: &mut Vec<DocumentOption>,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<(), AnalysisError> {
        let key = arguments.len();
        options.push(DocumentOption::json_key(key, key + 1));
        arguments.push(resolve_argument(&self.key, None, context, scope)?);
        arguments.push(self.value.analyze(key + 1, options, context, scope)?);
        Ok(())
    }
}

impl JsonArrayAggregate {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        self.constructor.analyze(
            "json_arrayagg",
            None,
            &self.arg,
            vec![DocumentOption::AbsentOnNull(self.absent_on_null)],
            context,
            scope,
        )
    }
}

impl JsonObjectAggregate {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        self.constructor.analyze(
            "json_objectagg",
            Some(&self.arg.key),
            &self.arg.value,
            vec![
                DocumentOption::AbsentOnNull(self.absent_on_null),
                DocumentOption::UniqueKeys(self.unique),
            ],
            context,
            scope,
        )
    }
}

impl JsonPredicate {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let mut options = vec![
            DocumentOption::JsonPredicate(self.item_type),
            DocumentOption::UniqueKeys(self.unique_keys),
        ];
        if let Some(format) = &self.format {
            format.record_input(0, &mut options);
        }
        let argument = resolve_argument(&self.expr, None, context, scope)?;
        if let Some(format) = &self.format {
            format.validate_input(argument.get_type().as_ref(), context)?;
        }
        validate_json_input(argument.get_type(), context)?;
        let not_null = argument.is_not_null();
        json_result("", vec![argument], options, None, "bool", not_null, context)
    }
}

#[cfg(test)]
mod test_json_predicate {
    use crate::{
        ast::document::JsonValueType, sem::DocumentOption, test_helpers::query::document_expression,
    };

    #[test]
    fn retains_object_and_unique_key_checks() -> testresult::TestResult {
        let document = document_expression("SELECT JSON_OBJECT() IS JSON OBJECT WITH UNIQUE KEYS")?;
        assert!(document.options().starts_with(&[
            DocumentOption::JsonPredicate(JsonValueType::Object),
            DocumentOption::UniqueKeys(true),
        ]));
        Ok(())
    }
}

impl JsonParse {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let mut options = vec![DocumentOption::UniqueKeys(self.unique_keys)];
        let argument = self.expr.analyze_document(&mut options, context, scope)?;
        let not_null = argument.is_not_null();
        json_result(
            "json",
            vec![argument],
            options,
            self.output.as_ref(),
            "json",
            not_null,
            context,
        )
    }
}

impl JsonScalar {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let argument = resolve_argument(&self.expr, None, context, scope)?;
        let not_null = argument.is_not_null();
        json_result(
            "json_scalar",
            vec![argument],
            Vec::new(),
            self.output.as_ref(),
            "json",
            not_null,
            context,
        )
    }
}

impl JsonSerialize {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let mut options = Vec::new();
        let argument = self.expr.analyze_document(&mut options, context, scope)?;
        let not_null = argument.is_not_null();
        json_result(
            "json_serialize",
            vec![argument],
            options,
            self.output.as_ref(),
            "text",
            not_null,
            context,
        )
    }
}

impl JsonObject {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let mut options = vec![
            DocumentOption::AbsentOnNull(self.absent_on_null),
            DocumentOption::UniqueKeys(self.unique),
        ];
        let mut arguments = Vec::new();
        for pair in &self.exprs {
            pair.analyze(&mut arguments, &mut options, context, scope)?;
        }
        json_result(
            "json_object",
            arguments,
            options,
            self.output.as_ref(),
            "json",
            Some(true),
            context,
        )
    }
}

impl JsonArray {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let mut options = vec![DocumentOption::AbsentOnNull(self.absent_on_null)];
        let mut arguments = Vec::new();
        for item in &self.exprs {
            arguments.push(item.analyze(arguments.len(), &mut options, context, scope)?);
        }
        json_result(
            "json_array",
            arguments,
            options,
            self.output.as_ref(),
            "json",
            Some(true),
            context,
        )
    }
}

impl JsonArrayQuery {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let query = SelectStatement::from_ast_in(&self.query, context, Some(scope))?;
        let input = query.result_columns().scalar_type();
        if let Some(format) = &self.format
            && format.is_explicit()
        {
            format.validate_input(input.as_ref(), context)?;
            validate_json_input(input.clone(), context)?;
        }
        let default_type =
            if input.is_some_and(|ty| ty.same_catalog_type(&pg_type("jsonb"), context)) {
                "jsonb"
            } else {
                "json"
            };
        let argument = SemScalarExpr::array_subquery(context, &query)?;
        let mut options = vec![
            DocumentOption::ArrayQuery(0),
            DocumentOption::AbsentOnNull(self.absent_on_null),
        ];
        if let Some(format) = &self.format {
            format.record_input(0, &mut options);
        }
        let not_null = context
            .postgres_version()
            .map(|version| version.major() >= 19);
        json_result(
            "json_array",
            vec![argument],
            options,
            self.output.as_ref(),
            default_type,
            not_null,
            context,
        )
    }
}

#[cfg(test)]
mod test_json_array_query {
    use crate::{sem::DocumentOption, test_helpers::query::document_expression};

    #[test]
    fn records_the_subquery_as_the_array_operand() -> testresult::TestResult {
        let document = document_expression("SELECT JSON_ARRAY(SELECT 1)")?;
        assert!(
            document
                .options()
                .starts_with(&[DocumentOption::ArrayQuery(0)])
        );
        Ok(())
    }
}

impl JsonBehavior {
    fn analyze(
        &self,
        expected: Option<&TypeReference>,
        arguments: &mut Vec<SemScalarExpr>,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Option<usize>, AnalysisError> {
        if let Some(expr) = &self.expr {
            let argument = resolve_argument(expr, None, context, scope)?;
            DocumentScalarExpr::validate_json_default(&argument, context)?;
            let argument = if let Some(target) = expected {
                coerce_json_default(argument, target, context)?
            } else {
                argument
            };
            let operand = arguments.len();
            arguments.push(argument);
            return Ok(Some(operand));
        }
        Ok(None)
    }
}

fn coerce_json_default(
    argument: SemScalarExpr,
    target: &TypeReference,
    context: &mut impl ParseContext,
) -> Result<SemScalarExpr, AnalysisError> {
    let Some(source) = argument.get_type() else {
        return convert_explicit(argument, target, context);
    };
    if source.same_catalog_type(target, context) {
        return Ok(argument);
    }
    // PostgreSQL's transformJsonBehavior uses json_populate_type at runtime
    // for jsonb and boolean values. Boolean to int4 (including domains over
    // int4) instead uses PostgreSQL's boolean-to-integer cast.
    if source.same_catalog_type(&pg_type("jsonb"), context)
        || (source.same_catalog_type(&pg_type("bool"), context)
            && !CommonType::base_type(context, target).same_catalog_type(&pg_type("int4"), context))
    {
        return Ok(argument);
    }
    // String and bit-string targets use assignment coercion in PostgreSQL.
    if target
        .definition_from_catalog(context)
        .is_some_and(|definition| {
            definition
                .category(context)
                .is_some_and(|category| matches!(category.code(), 'S' | 'V'))
        })
    {
        let conversion = context.get_assignment_cast(&source, target);
        if conversion.is_none() {
            context.report_analysis_problem(AnalysisProblem::explicit_cast_not_defined(
                source.diagnostic_type(context),
                target.diagnostic_type(context),
            ))?;
        }
        return SemScalarExpr::implicit_cast_with_conversion(
            context,
            target,
            &argument,
            conversion.as_ref(),
        );
    }
    convert_explicit(argument, target, context)
}

fn validate_json_quotes(
    quotes: JsonQuotes,
    wrapper: JsonWrapper,
    context: &mut impl ParseContext,
) -> Result<(), AnalysisError> {
    if matches!(quotes, JsonQuotes::Omit)
        && matches!(
            wrapper,
            JsonWrapper::Conditional | JsonWrapper::Unconditional
        )
    {
        context.report_analysis_problem(AnalysisProblem::query(QueryProblem::InvalidDocument(
            DocumentProblem::QuotesWithWrapper,
        )))?;
    }
    Ok(())
}

impl JsonExprOp {
    const fn accepts_behavior(self, behavior: JsonBehaviorType) -> bool {
        matches!(
            (self, behavior),
            (_, JsonBehaviorType::Error)
                | (
                    Self::Exists,
                    JsonBehaviorType::True | JsonBehaviorType::False | JsonBehaviorType::Unknown
                )
                | (
                    Self::Query | Self::Value,
                    JsonBehaviorType::Null | JsonBehaviorType::Default
                )
                | (
                    Self::Query,
                    JsonBehaviorType::Empty
                        | JsonBehaviorType::EmptyArray
                        | JsonBehaviorType::EmptyObject
                )
        )
    }
}

#[cfg(test)]
mod test_json_path_behavior {
    use crate::ast::document::{JsonBehaviorType, JsonExprOp};

    #[rstest::rstest]
    #[case(JsonExprOp::Exists, JsonBehaviorType::False, true)]
    #[case(JsonExprOp::Exists, JsonBehaviorType::Unknown, true)]
    #[case(JsonExprOp::Exists, JsonBehaviorType::Default, false)]
    #[case(JsonExprOp::Query, JsonBehaviorType::EmptyArray, true)]
    #[case(JsonExprOp::Query, JsonBehaviorType::EmptyObject, true)]
    #[case(JsonExprOp::Query, JsonBehaviorType::Unknown, false)]
    #[case(JsonExprOp::Value, JsonBehaviorType::Default, true)]
    #[case(JsonExprOp::Value, JsonBehaviorType::Error, true)]
    #[case(JsonExprOp::Value, JsonBehaviorType::True, false)]
    #[case(JsonExprOp::Value, JsonBehaviorType::EmptyArray, false)]
    fn checks_fallback_against_the_path_operation(
        #[case] operation: JsonExprOp,
        #[case] behavior: JsonBehaviorType,
        #[case] expected: bool,
    ) {
        assert_eq!(operation.accepts_behavior(behavior), expected);
    }
}

impl JsonFunction {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let (name, default_type) = match self.op {
            JsonExprOp::Exists => ("json_exists", "bool"),
            JsonExprOp::Query => ("json_query", "jsonb"),
            JsonExprOp::Value => ("json_value", "text"),
            JsonExprOp::Table => {
                return AnalysisError::raise_unexpected_input("JSON_TABLE is a table source");
            }
        };
        validate_json_quotes(self.quotes, self.wrapper, context)?;
        let mut options = vec![
            DocumentOption::path(0, 1),
            DocumentOption::Wrapper(self.wrapper),
            DocumentOption::Quotes(self.quotes),
        ];
        let item = self
            .context_item
            .analyze_path_input(&mut options, context, scope)?;
        let path = resolve_argument(&self.pathspec, None, context, scope)?;
        let path = convert_explicit(path, &pg_type("jsonpath"), context)?;
        let not_null = Some(self.result_is_not_null(&item, &path));
        let mut arguments = vec![item, path];
        for passing in &self.passing {
            let operand = arguments.len();
            options.push(DocumentOption::passing(passing.name.clone(), operand));
            arguments.push(passing.val.analyze(operand, &mut options, context, scope)?);
        }
        let (target, format) = resolve_json_output(self.output.as_ref(), default_type, context)?;
        if let Some(format) = format {
            if format.is_explicit() && !matches!(self.op, JsonExprOp::Query) {
                context.report_analysis_problem(AnalysisProblem::query(
                    QueryProblem::InvalidDocument(DocumentProblem::ReturningFormat),
                ))?;
            }
            if let Some(target) = &target {
                format.validate_output(target, context)?;
            }
            options.push(DocumentOption::OutputFormat(format.semantic()));
        }
        for (on_empty, behavior) in [(true, &self.on_empty), (false, &self.on_error)] {
            if let Some(behavior) = behavior {
                if !self.op.accepts_behavior(behavior.btype) {
                    context.report_analysis_problem(AnalysisProblem::query(
                        QueryProblem::InvalidDocument(DocumentProblem::PathBehavior),
                    ))?;
                }
                let default = behavior.analyze(target.as_ref(), &mut arguments, context, scope)?;
                options.push(if on_empty {
                    DocumentOption::on_empty(behavior.btype, default)
                } else {
                    DocumentOption::on_error(behavior.btype, default)
                });
            }
        }
        Ok(DocumentScalarExpr::new(
            name, arguments, options, target, not_null,
        ))
    }
}

impl JsonFunction {
    fn result_is_not_null(&self, item: &SemScalarExpr, path: &SemScalarExpr) -> bool {
        matches!(self.op, JsonExprOp::Exists)
            && self.on_error.as_ref().is_none_or(|behavior| {
                !matches!(
                    behavior.btype,
                    JsonBehaviorType::Unknown | JsonBehaviorType::Null
                )
            })
            && item.is_not_null() == Some(true)
            && path.is_not_null() == Some(true)
    }
}

impl JsonAggregate {
    fn analyze(
        &self,
        name: &str,
        key: Option<&Expr>,
        value: &JsonValue,
        mut options: Vec<DocumentOption>,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DocumentScalarExpr, AnalysisError> {
        let capture = ReferenceCapture::default();
        let grouped_scope;
        let argument_scope = if self.over.is_some() {
            scope
        } else {
            grouped_scope = scope
                .with_grouping_capture(&capture)
                .with_grouping_placement("aggregate argument");
            &grouped_scope
        };
        let mut arguments = Vec::new();
        if let Some(key) = key {
            options.push(DocumentOption::json_key(0, 1));
            arguments.push(resolve_argument(key, None, context, argument_scope)?);
        }
        arguments.push(value.analyze(arguments.len(), &mut options, context, argument_scope)?);
        let modifiers = FunctionModifiers::from_ast_clauses(
            &[],
            &self.agg_order,
            &self.agg_filter,
            &self.over,
            context,
            argument_scope,
        )?;
        modifiers.validate_window_aggregate(context)?;
        if self.over.is_some() {
            scope.grouping_scope().window();
        } else {
            capture.register_aggregate(context, scope.grouping_scope())?;
        }
        Ok(json_result(
            name,
            arguments,
            options,
            self.output.as_ref(),
            "json",
            Some(false),
            context,
        )?
        .with_modifiers(modifiers))
    }
}

#[cfg(test)]
mod test_json_aggregate {
    use crate::{sem::DocumentOption, test_helpers::query::document_expression};

    #[rstest::rstest]
    #[case("SELECT JSON_ARRAYAGG(1 ABSENT ON NULL)", &[DocumentOption::AbsentOnNull(true)])]
    #[case(
        "SELECT JSON_OBJECTAGG('k': 1 NULL ON NULL WITH UNIQUE KEYS)",
        &[DocumentOption::AbsentOnNull(false), DocumentOption::UniqueKeys(true), DocumentOption::json_key(0, 1)]
    )]
    fn retains_aggregate_policy_and_operand_roles(
        #[case] sql: &str,
        #[case] expected: &[DocumentOption],
    ) -> testresult::TestResult {
        let document = document_expression(sql)?;
        assert!(document.options().starts_with(expected));
        Ok(())
    }
}
