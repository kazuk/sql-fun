use std::collections::HashSet;

use crate::{
    ast::{
        Dialect, Expr, Literal,
        document::{
            JsonBehaviorType, JsonColumn, JsonExprOp, JsonFormat, JsonPath, JsonQuotes, JsonTable,
            JsonTableColumnType, JsonWrapper,
            analysis::{
                convert_explicit, is_json_text, is_json_type, pg_type, resolve_argument,
                resolve_type, validate_json_quotes,
            },
        },
    },
    context::ParseContext,
    names::ColumnName,
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, ColumnDefinition, CommonType, DataSource,
        DeclaredOutput, DocumentOption, JsonTableColumn, JsonTableSource, ScalarAnalysisContext,
        SemScalarExpr, TypeReference, WithTypmod,
    },
};
use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

impl JsonTable {
    pub(crate) fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DataSource, AnalysisError> {
        if context.dialect() != Dialect::postgres()
            || context
                .postgres_version()
                .is_some_and(|version| version.major() < 17)
        {
            let selected = context
                .metadata()
                .engine_version()
                .as_ref()
                .map(ToString::to_string);
            context.report_analysis_problem(AnalysisProblem::incompatible_engine_version(
                "JSON_TABLE",
                17,
                selected.as_deref(),
            ))?;
        }
        let alias = self.alias.as_ref().map_or_else(
            || AliasSpec::from_local_name("json_table"),
            AliasSpec::from_ast,
        );
        let mut options = vec![DocumentOption::path(0, 1)];
        let item = self
            .context_item
            .analyze_path_input(&mut options, context, scope)?;
        let item = if item.get_type().is_none()
            && self
                .context_item
                .format
                .as_ref()
                .is_none_or(|format| !format.is_explicit())
        {
            SemScalarExpr::explicit_cast(&item, &pg_type("jsonb"))
        } else {
            item
        };
        let path = self.pathspec.analyze(context, scope)?;
        let mut arguments = vec![item, path];
        // PostgreSQL accepts repeated names and uses the first matching value.
        for passing in &self.passing {
            let operand = arguments.len();
            options.push(DocumentOption::passing(passing.name.clone(), operand));
            arguments.push(passing.val.analyze(operand, &mut options, context, scope)?);
        }
        if let Some(error) = &self.on_error {
            if !matches!(
                error.btype,
                JsonBehaviorType::Error | JsonBehaviorType::Empty | JsonBehaviorType::EmptyArray
            ) {
                report(DocumentProblem::PathBehavior, context)?;
            }
            options.push(DocumentOption::on_error(error.btype, None));
        }
        let mut state = ColumnAnalysis {
            arguments: &mut arguments,
            names: HashSet::new(),
            width: 0,
        };
        let root_name = if self.pathspec.name.is_empty() {
            "json_table_path_0"
        } else {
            &self.pathspec.name
        };
        state.reserve(root_name, context)?;
        let columns = state.analyze_path(&self.columns, false, context, scope)?;
        DeclaredOutput::validate_alias_width(
            &alias,
            state.width,
            DocumentProblem::TableAliasWidth,
            context,
        )?;
        Ok(DataSource::JsonTable(Box::new(JsonTableSource::new(
            alias,
            arguments,
            options,
            root_name.to_owned(),
            columns,
        ))))
    }
}

#[cfg(test)]
mod test_json_table_version {
    use crate::test_helpers::query::source_namespace_statement_at_version;

    #[test]
    fn reports_json_table_for_pre_17_targets() {
        let sql = "SELECT 1 FROM JSON_TABLE('{}', '$' COLUMNS (n int)) jt";
        for version in ["15", "16"] {
            let analyzed = source_namespace_statement_at_version(sql, version);
            assert!(
                analyzed
                    .context()
                    .reported_problems()
                    .iter()
                    .any(|problem| problem.code() == "incompatible_engine_version"),
                "PostgreSQL {version}",
            );
        }
    }
}

impl JsonPath {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<SemScalarExpr, AnalysisError> {
        if !matches!(self.string, Expr::Literal(Literal::String(_))) {
            report(DocumentProblem::TablePathConstant, context)?;
        }
        let expression = resolve_argument(&self.string, None, context, scope)?;
        convert_explicit(expression, &pg_type("jsonpath"), context)
    }
}

struct ColumnAnalysis<'a> {
    arguments: &'a mut Vec<SemScalarExpr>,
    names: HashSet<String>,
    width: usize,
}

impl ColumnAnalysis<'_> {
    fn reserve(
        &mut self,
        name: &str,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if !name.is_empty() && !self.names.insert(name.to_owned()) {
            report(
                DocumentProblem::TableDuplicateName(name.to_owned()),
                context,
            )?;
        }
        Ok(())
    }

    fn analyze_path(
        &mut self,
        columns: &[JsonColumn],
        null_extended: bool,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Vec<JsonTableColumn>, AnalysisError> {
        let mut has_ordinality = false;
        columns
            .iter()
            .map(|column| {
                if matches!(column.coltype, JsonTableColumnType::ForOrdinality)
                    && std::mem::replace(&mut has_ordinality, true)
                {
                    report(DocumentProblem::TableDuplicateOrdinality, context)?;
                }
                column.analyze(self, null_extended, context, scope)
            })
            .collect()
    }
}

impl JsonColumn {
    fn analyze(
        &self,
        state: &mut ColumnAnalysis<'_>,
        null_extended: bool,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<JsonTableColumn, AnalysisError> {
        state.reserve(&self.name, context)?;
        let (path_name, path_operand) = if let Some(path) = &self.pathspec {
            state.reserve(&path.name, context)?;
            let index = state.arguments.len();
            state.arguments.push(path.analyze(context, scope)?);
            (path.name.clone(), Some(index))
        } else {
            (String::new(), None)
        };
        let mut options = Vec::new();
        let (definition, children) = if matches!(self.coltype, JsonTableColumnType::Nested) {
            // The parent survives an empty child and sibling branches are union-joined.
            (
                None,
                state.analyze_path(&self.columns, true, context, scope)?,
            )
        } else {
            state.width += 1;
            (
                Some(self.analyze_output(state, &mut options, null_extended, context, scope)?),
                Vec::new(),
            )
        };
        Ok(JsonTableColumn::new(
            self.coltype,
            definition,
            path_name,
            path_operand,
            options,
            children,
        ))
    }

    fn analyze_output(
        &self,
        state: &mut ColumnAnalysis<'_>,
        options: &mut Vec<DocumentOption>,
        null_extended: bool,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<ColumnDefinition, AnalysisError> {
        let ordinality = matches!(self.coltype, JsonTableColumnType::ForOrdinality);
        let exists = matches!(self.coltype, JsonTableColumnType::Exists);
        let target = if ordinality {
            Some(pg_type("int4"))
        } else if let Some(type_name) = &self.type_name {
            resolve_type(type_name, context)?
        } else {
            None
        };
        let formatted = self.format.as_ref().is_some_and(JsonFormat::is_explicit);
        let operation = self.output_operation(target.as_ref(), formatted, context);
        self.validate_format(options, target.as_ref(), formatted, context)?;
        for (on_empty, behavior) in [(true, &self.on_empty), (false, &self.on_error)] {
            if let Some(behavior) = behavior {
                if (exists && on_empty) || !operation.accepts_behavior(behavior.btype) {
                    report(DocumentProblem::PathBehavior, context)?;
                }
                let operand = behavior.analyze(target.as_ref(), state.arguments, context, scope)?;
                options.push(if on_empty {
                    DocumentOption::on_empty(behavior.btype, operand)
                } else {
                    DocumentOption::on_error(behavior.btype, operand)
                });
            }
        }
        self.output_definition(target.as_ref(), null_extended, context)
    }

    fn output_operation(
        &self,
        target: Option<&TypeReference>,
        formatted: bool,
        context: &impl ParseContext,
    ) -> JsonExprOp {
        if matches!(self.coltype, JsonTableColumnType::Exists) {
            JsonExprOp::Exists
        } else if formatted
            || !matches!(self.quotes, JsonQuotes::Unspec)
            || !matches!(self.wrapper, JsonWrapper::Unspec)
            || target.is_some_and(|target| {
                let base = CommonType::base_type(context, target);
                is_json_type(&base, context)
                    || base
                        .definition_from_catalog(context)
                        .is_some_and(|definition| definition.is_composite_type())
            })
        {
            JsonExprOp::Query
        } else {
            JsonExprOp::Value
        }
    }

    fn output_definition(
        &self,
        target: Option<&TypeReference>,
        null_extended: bool,
        context: &mut impl ParseContext,
    ) -> Result<ColumnDefinition, AnalysisError> {
        let not_null = matches!(self.coltype, JsonTableColumnType::ForOrdinality)
            || (matches!(self.coltype, JsonTableColumnType::Exists)
                && self
                    .on_error
                    .as_ref()
                    .is_none_or(|behavior| !matches!(behavior.btype, JsonBehaviorType::Unknown)));
        let mut definition = ColumnDefinition::new(
            &Some(ColumnName::from(self.name.as_str())),
            target,
            Some(!null_extended && not_null),
            &[],
        );
        if let Some(type_name) = &self.type_name {
            let declaration = WithTypmod::from_ast_declaration(type_name, target, context)?;
            if let Some(message) = declaration.validation_error() {
                context.report_analysis_problem(AnalysisProblem::parameter_constraint(message))?;
            }
            definition.retain_requested_type(&declaration);
        }
        Ok(definition)
    }

    fn validate_format(
        &self,
        options: &mut Vec<DocumentOption>,
        target: Option<&TypeReference>,
        formatted: bool,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        validate_json_quotes(self.quotes, self.wrapper, context)?;
        options.extend([
            DocumentOption::Wrapper(self.wrapper),
            DocumentOption::Quotes(self.quotes),
        ]);
        if let Some(format) = &self.format {
            if let Some(target) = target
                && formatted
            {
                format.validate_output(target, context)?;
                let base = CommonType::base_type(context, target);
                if !is_json_type(&base, context) && !is_json_text(&base, context) {
                    context.report_analysis_problem(AnalysisProblem::explicit_cast_not_defined(
                        &pg_type("jsonb"),
                        target,
                    ))?;
                }
            }
            options.push(DocumentOption::OutputFormat(format.semantic()));
        }
        Ok(())
    }
}

fn report(problem: DocumentProblem, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
    context.report_analysis_problem(AnalysisProblem::query(QueryProblem::InvalidDocument(
        problem,
    )))
}
