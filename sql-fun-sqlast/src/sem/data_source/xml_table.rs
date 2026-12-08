use crate::sem::cast_resolution::CastResolution;
use crate::{
    context::ParseContext,
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, ColumnDefinition, CommonType,
        DataSourceRowsFromFunc, DeclaredOutput, SemScalarExpr, TypeReference,
        scalar_expr::ColumnReferenceExpr,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};
use ::sql_fun_core::analysis_problem::{DocumentProblem, QueryProblem};

/// A PostgreSQL XMLTABLE source with its SQL operands and ordered declarations.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct XmlTableSource {
    alias: AliasSpec,
    document: XmlOperand,
    row_path: XmlOperand,
    namespaces: Vec<XmlNamespace>,
    columns: Vec<XmlTableColumn>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct XmlNamespace {
    name: Option<String>,
    uri: XmlOperand,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct XmlTableColumn {
    definition: ColumnDefinition,
    ordinality: bool,
    path: Option<XmlOperand>,
    default: Option<XmlOperand>,
}

impl XmlNamespace {
    pub(crate) fn new(name: Option<&str>, uri: XmlOperand) -> Self {
        Self {
            name: name.map(str::to_owned),
            uri,
        }
    }
}

impl XmlTableColumn {
    pub(crate) const fn new(
        definition: ColumnDefinition,
        ordinality: bool,
        path: Option<XmlOperand>,
        default: Option<XmlOperand>,
    ) -> Self {
        Self {
            definition,
            ordinality,
            path,
            default,
        }
    }
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct XmlOperand {
    expression: SemScalarExpr,
    target: Option<TypeReference>,
    invalid_placement: bool,
}

impl XmlTableSource {
    pub(crate) const fn new(
        alias: AliasSpec,
        document: XmlOperand,
        row_path: XmlOperand,
        namespaces: Vec<XmlNamespace>,
        columns: Vec<XmlTableColumn>,
    ) -> Self {
        Self {
            alias,
            document,
            row_path,
            namespaces,
            columns,
        }
    }

    pub(super) const fn alias(&self) -> &AliasSpec {
        &self.alias
    }

    pub(super) fn declared_output(&self) -> DeclaredOutput<'_> {
        DeclaredOutput::new(
            &self.alias,
            self.columns
                .iter()
                .map(|column| &column.definition)
                .collect(),
            ColumnReferenceExpr::XmlTableColumn,
        )
    }

    pub(super) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.document.walk(visitor)?;
        self.row_path.walk(visitor)?;
        for namespace in &mut self.namespaces {
            namespace.uri.walk(visitor)?;
        }
        for column in &mut self.columns {
            for operand in column.path.iter_mut().chain(&mut column.default) {
                operand.walk(visitor)?;
            }
        }
        Ok(())
    }

    pub(super) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.document.expression.visit(visitor)?;
        self.row_path.expression.visit(visitor)?;
        for namespace in &self.namespaces {
            namespace.uri.expression.visit(visitor)?;
        }
        for column in &self.columns {
            column.definition.visit_references(visitor)?;
            for operand in column.path.iter().chain(&column.default) {
                operand.expression.visit(visitor)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_xml_table_source {
    use crate::{
        context::ParseContext,
        names::AliasName,
        sem::{
            AnalysisError, DataSource, PgBuiltInType, SemScalarExpr, TypeReference,
            traversal::SemanticVisitor,
        },
        test_helpers::query::source_namespace_statement,
    };

    #[derive(Default)]
    struct Parameters(usize);

    impl SemanticVisitor for Parameters {
        fn expression(&mut self, value: &SemScalarExpr) -> Result<(), AnalysisError> {
            if matches!(value, SemScalarExpr::Param(_)) {
                self.0 += 1;
            }
            Ok(())
        }
    }

    #[test]
    fn retains_and_visits_default_namespace_expression() {
        let analyzed = source_namespace_statement(
            "SELECT t.* FROM XMLTABLE(XMLNAMESPACES(DEFAULT $1),
              $2 PASSING $3 COLUMNS n FOR ORDINALITY, v int PATH $4 DEFAULT $5) t",
        );
        let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let from = query
            .query_clauses()
            .unwrap()
            .body()
            .source_scope()
            .unwrap();
        let (source, _) = from.resolve_alias(&AliasName::from("t")).unwrap();
        let DataSource::XmlTable(source) = source else {
            panic!("expected an XMLTABLE source");
        };
        assert_eq!(source.namespaces.len(), 1);
        assert_eq!(source.namespaces[0].name, None);
        assert!(source.columns[0].ordinality);

        let constraints = analyzed.context().parameter_constraints();
        for (position, target) in (1..).zip([
            PgBuiltInType::text(),
            PgBuiltInType::text(),
            TypeReference::from_master_type_name("xml"),
            PgBuiltInType::text(),
            PgBuiltInType::int4(),
        ]) {
            let constraint = constraints.parameter(position).expect("XMLTABLE parameter");
            assert!(constraint.constraint().allows(&target));
        }

        let mut parameters = Parameters::default();
        source.namespaces[0]
            .uri
            .expression
            .visit(&mut parameters)
            .unwrap();
        assert_eq!(parameters.0, 1);
        source.visit(&mut parameters).unwrap();
        assert_eq!(parameters.0, 6);
    }
}

impl XmlOperand {
    pub(crate) fn resolve(
        mut expression: SemScalarExpr,
        target: Option<TypeReference>,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let invalid_placement =
            DataSourceRowsFromFunc::validate_argument(context, &mut expression)?;
        let mut operand = Self {
            expression,
            target,
            invalid_placement,
        };
        if invalid_placement {
            operand.target = None;
        } else {
            operand.coerce_known_type(context)?;
        }
        Ok(operand)
    }

    fn coerce_known_type(&mut self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        if let (Some(target), Some(source)) = (&self.target, self.expression.common_type_input())
            && &source != target
        {
            if source == CommonType::unknown()
                || source.assignment_match_context(target, context).is_some()
            {
                let conversion = context.get_assignment_cast(&source, target);
                self.expression = SemScalarExpr::implicit_cast_with_conversion(
                    context,
                    target,
                    &self.expression,
                    conversion.as_ref(),
                )?;
            } else {
                context.report_analysis_problem(AnalysisProblem::query(
                    QueryProblem::InvalidDocument(DocumentProblem::XmlOperandType),
                ))?;
                self.target = None;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_placement(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if !self.invalid_placement {
            self.invalid_placement =
                DataSourceRowsFromFunc::validate_argument(context, &mut self.expression)?;
        }
        Ok(())
    }

    fn walk<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.expression.walk(visitor)?;
        if let Some(target) = &self.target {
            visitor.assignment_value(&mut self.expression, target)?;
        }
        visitor.xml_operand(self)
    }
}

crate::sem::definition::definition_struct!(XmlTableSource {
    plain: [alias],
    nested: [document, row_path, namespaces, columns],
    analysis: [],
});

crate::sem::definition::definition_struct!(XmlNamespace {
    plain: [name],
    nested: [uri],
    analysis: [],
});

crate::sem::definition::definition_struct!(XmlTableColumn {
    plain: [ordinality],
    nested: [definition, path, default],
    analysis: [],
});

crate::sem::definition::definition_struct!(XmlOperand {
    plain: [],
    nested: [expression],
    analysis: [target, invalid_placement],
});
