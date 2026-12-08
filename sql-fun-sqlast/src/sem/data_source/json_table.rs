use crate::{
    ast::document::JsonTableColumnType,
    sem::{
        AliasSpec, AnalysisError, ColumnDefinition, DeclaredOutput, DocumentOption, SemScalarExpr,
        scalar_expr::ColumnReferenceExpr,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// An analyzed SQL/JSON table source, including its nested path hierarchy.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JsonTableSource {
    alias: AliasSpec,
    arguments: Vec<SemScalarExpr>,
    options: Vec<DocumentOption>,
    row_path_name: String,
    columns: Vec<JsonTableColumn>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct JsonTableColumn {
    kind: JsonTableColumnType,
    definition: Option<ColumnDefinition>,
    path_name: String,
    path_operand: Option<usize>,
    options: Vec<DocumentOption>,
    children: Vec<Self>,
}

impl JsonTableColumn {
    pub(crate) const fn new(
        kind: JsonTableColumnType,
        definition: Option<ColumnDefinition>,
        path_name: String,
        path_operand: Option<usize>,
        options: Vec<DocumentOption>,
        children: Vec<Self>,
    ) -> Self {
        Self {
            kind,
            definition,
            path_name,
            path_operand,
            options,
            children,
        }
    }
}

impl JsonTableSource {
    pub(crate) const fn new(
        alias: AliasSpec,
        arguments: Vec<SemScalarExpr>,
        options: Vec<DocumentOption>,
        row_path_name: String,
        columns: Vec<JsonTableColumn>,
    ) -> Self {
        Self {
            alias,
            arguments,
            options,
            row_path_name,
            columns,
        }
    }

    pub(super) const fn alias(&self) -> &AliasSpec {
        &self.alias
    }

    fn output(&self) -> Vec<&ColumnDefinition> {
        let mut output = Vec::new();
        JsonTableColumn::append_output(&self.columns, &mut output);
        output
    }

    pub(super) fn declared_output(&self) -> DeclaredOutput<'_> {
        DeclaredOutput::new(
            &self.alias,
            self.output(),
            ColumnReferenceExpr::JsonTableColumn,
        )
    }
}

impl JsonTableColumn {
    fn append_output<'a>(columns: &'a [Self], output: &mut Vec<&'a ColumnDefinition>) {
        for column in columns {
            if let Some(definition) = &column.definition {
                output.push(definition);
            }
        }
        for column in columns {
            Self::append_output(&column.children, output);
        }
    }
}

impl JsonTableSource {
    pub(super) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for argument in &mut self.arguments {
            argument.walk(visitor)?;
        }
        Ok(())
    }

    pub(super) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for argument in &self.arguments {
            argument.visit(visitor)?;
        }
        for definition in self.output() {
            definition.visit_references(visitor)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_analyzed_json_table {
    use crate::{
        ast::document::JsonBehaviorType,
        context::ParseContext,
        names::AliasName,
        sem::{ColumnReferenceExpr, DataSource, DocumentOption, SemScalarExpr},
        test_helpers::query::source_namespace_statement,
    };

    #[test]
    fn source_retains_nested_behavior_and_parameter_operands() {
        let analyzed = source_namespace_statement(
            "SELECT jt.child FROM JSON_TABLE($1, '$' PASSING $2 AS filter
              COLUMNS (NESTED PATH '$.a[*]' AS child_path COLUMNS
                (child int PATH '$.b' DEFAULT 7 ON EMPTY)) ERROR ON ERROR) jt",
        );
        let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let from = query
            .query_clauses()
            .unwrap()
            .body()
            .source_scope()
            .unwrap();
        let (source, _) = from.resolve_alias(&AliasName::from("jt")).unwrap();
        let DataSource::JsonTable(source) = source else {
            panic!("expected a JSON_TABLE source");
        };
        assert!(
            source
                .options
                .contains(&DocumentOption::on_error(JsonBehaviorType::Error, None))
        );
        assert_eq!(source.columns[0].path_name, "child_path");
        assert!(
            source.columns[0].children[0]
                .options
                .contains(&DocumentOption::on_empty(
                    JsonBehaviorType::Default,
                    Some(5)
                ))
        );
        let expression = query.result_columns().get_column_at(0).unwrap();
        assert!(matches!(
            expression.expression(),
            Some(SemScalarExpr::ColumnRef(
                ColumnReferenceExpr::JsonTableColumn(_)
            ))
        ));
        let parameters = analyzed.context().parameter_constraints();
        assert!(parameters.parameter(1).is_some());
        assert!(parameters.parameter(2).is_some());
    }
}

crate::sem::definition::definition_struct!(JsonTableSource {
    plain: [alias, options, row_path_name],
    nested: [arguments, columns],
    analysis: [],
});

crate::sem::definition::definition_struct!(JsonTableColumn {
    plain: [kind, path_name, path_operand, options],
    nested: [definition, children],
    analysis: [],
});
