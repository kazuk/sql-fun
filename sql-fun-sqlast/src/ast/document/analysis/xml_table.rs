use std::collections::HashSet;

use crate::{
    ast::{
        Expr,
        document::{
            XmlColumn, XmlTable,
            analysis::{resolve_type, xml_type},
        },
    },
    context::ParseContext,
    names::ColumnName,
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, ColumnDefinition, DataSource, DeclaredOutput,
        PgBuiltInType, ScalarAnalysisContext, SemScalarExpr, TypeReference, WithTypmod,
        XmlNamespace, XmlOperand, XmlTableColumn, XmlTableSource,
    },
};
use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

impl XmlTable {
    pub(crate) fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<DataSource, AnalysisError> {
        let alias = self.alias.as_ref().map_or_else(
            || AliasSpec::from_local_name("xmltable"),
            AliasSpec::from_ast,
        );
        let scope = scope.with_grouping_placement("XMLTABLE");
        let Some(document) = &self.docexpr else {
            return AnalysisError::raise_unexpected_input("XMLTABLE PASSING expression");
        };
        let row_path = operand(&self.rowexpr, Some(PgBuiltInType::text()), context, &scope)?;
        let document = operand(document, Some(xml_type()), context, &scope)?;
        let columns = self.analyze_columns(context, &scope)?;
        let namespaces = self.analyze_namespaces(context, &scope)?;
        DeclaredOutput::validate_alias_width(
            &alias,
            columns.len(),
            DocumentProblem::XmlTableAliasWidth,
            context,
        )?;
        Ok(DataSource::XmlTable(Box::new(XmlTableSource::new(
            alias, document, row_path, namespaces, columns,
        ))))
    }

    fn analyze_columns(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Vec<XmlTableColumn>, AnalysisError> {
        let mut seen = HashSet::new();
        let mut ordinality = false;
        self.columns
            .iter()
            .map(|column| {
                if !seen.insert(column.colname.as_str()) {
                    report(
                        DocumentProblem::XmlTableDuplicateColumn(column.colname.clone()),
                        context,
                    )?;
                }
                if column.for_ordinality && std::mem::replace(&mut ordinality, true) {
                    report(DocumentProblem::XmlTableDuplicateOrdinality, context)?;
                }
                column.analyze(context, scope)
            })
            .collect()
    }

    fn analyze_namespaces(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Vec<XmlNamespace>, AnalysisError> {
        let mut seen = HashSet::new();
        self.namespaces
            .iter()
            .map(|namespace| {
                let name = namespace.alias();
                if !seen.insert(name.as_deref()) {
                    let problem = name
                        .as_ref()
                        .map_or(DocumentProblem::XmlTableDuplicateDefaultNamespace, |name| {
                            DocumentProblem::XmlTableDuplicateNamespace(name.clone())
                        });
                    report(problem, context)?;
                }
                let uri = operand(
                    namespace.expression(),
                    Some(PgBuiltInType::text()),
                    context,
                    scope,
                )?;
                Ok(XmlNamespace {
                    name: name.clone(),
                    uri,
                })
            })
            .collect()
    }
}

impl XmlColumn {
    fn analyze(
        &self,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<XmlTableColumn, AnalysisError> {
        let target = if self.for_ordinality {
            Some(PgBuiltInType::int4())
        } else if let Some(name) = &self.type_name {
            if name.set_of() {
                report(DocumentProblem::XmlTableSetOfColumn, context)?;
                None
            } else {
                resolve_type(name, context)?
            }
        } else {
            return AnalysisError::raise_unexpected_input("XMLTABLE column type");
        };
        let mut definition = ColumnDefinition::new(
            &Some(ColumnName::from(self.colname.as_str())),
            target.as_ref(),
            Some(self.for_ordinality || self.is_not_null),
            &[],
        );
        if let Some(name) = &self.type_name {
            let declaration = WithTypmod::from_ast_declaration(name, target.as_ref())?;
            if let Some(message) = declaration.validation_error() {
                context.report_analysis_problem(AnalysisProblem::parameter_constraint(message))?;
            }
            definition.retain_requested_type(&declaration);
        }
        let path = self
            .colexpr
            .as_ref()
            .map(|expr| operand(expr, Some(PgBuiltInType::text()), context, scope))
            .transpose()?;
        let default = self
            .coldefexpr
            .as_ref()
            .map(|expr| operand(expr, target, context, scope))
            .transpose()?;
        Ok(XmlTableColumn {
            definition,
            ordinality: self.for_ordinality,
            path,
            default,
        })
    }
}

fn operand(
    expr: &Expr,
    target: Option<TypeReference>,
    context: &mut impl ParseContext,
    scope: &ScalarAnalysisContext<'_>,
) -> Result<XmlOperand, AnalysisError> {
    let expression = SemScalarExpr::from_ast_scalar_in(expr, context, scope)?;
    XmlOperand::resolve(expression, target, context)
}

fn report(problem: DocumentProblem, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
    context.report_analysis_problem(AnalysisProblem::query(QueryProblem::InvalidDocument(
        problem,
    )))?;
    Ok(())
}
