use crate::{
    ast::{AlterDefinition, Expr as AstExpr, GeneratedColumnMode},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnCollection, ColumnConstraint, ColumnConstraintKind,
        ColumnConstraintTrait, ColumnRename, ForeignAction, ForeignAlterProblem, ParseContext,
        ScalarAnalysisContext, SemScalarExpr, SemanticVisitor, SemanticVisitorMut, TableExpression,
        create_foreign_table::{ActionResult, report_and_reject},
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;
use std::borrow::Cow;

/// generated column / computed column constraint
#[derive(Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize, Clone)]
pub struct GeneratedColumnConstraint {
    table_name: TableName,
    column_name: ColumnName,
    expr: TableExpression,
    generated_when: Option<GeneratedColumnMode>,
}

impl GeneratedColumnConstraint {
    pub(crate) fn stage_foreign(
        columns: &ColumnCollection,
        relation: &FullName,
        target_name: &FullName,
        name: ColumnName,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::Expression(expr) = definition else {
            return AnalysisError::raise_unexpected_none("generation expression");
        };
        let target = TableName::from(relation.clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(columns.check_scope_columns()),
            &target,
            None,
        );
        let Some(column) = columns.get_column_def(&name) else {
            return report_and_reject(
                context,
                target_name,
                ForeignAlterProblem::missing_column(&name),
            );
        };
        let Some(previous) = column.generated_constraint() else {
            return report_and_reject(
                context,
                target_name,
                ForeignAlterProblem::not_generated(&name),
            );
        };
        let generation = Self::resolve_in(
            context,
            &target,
            &name,
            expr,
            previous.mode().cloned(),
            &scope,
        )?;
        Ok(Some(ForeignAction::generation(name, generation)))
    }
}
impl GeneratedColumnConstraint {
    /// Analyzed generation expression, including any unresolved references.
    pub const fn expression(&self) -> &SemScalarExpr {
        self.expr.expression()
    }

    pub(super) const fn retained_expression_mut(&mut self) -> &mut TableExpression {
        &mut self.expr
    }

    pub(crate) const fn retained_expression(&self) -> &TableExpression {
        &self.expr
    }

    /// Explicit generation mode, if retained by the declaration.
    pub const fn mode(&self) -> Option<&GeneratedColumnMode> {
        self.generated_when.as_ref()
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            rename.rename_name(&mut self.column_name);
        }
    }

    pub(super) fn rename_expression(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.walk_expression(visitor)
    }

    /// Mutates a staged expression in place; discard it if the visitor fails.
    pub(crate) fn walk_expression(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.expr.edit().walk(visitor)
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.table_name.rename_reference(old, new);
    }

    pub(crate) fn is_stored(&self) -> bool {
        self.generated_when == Some(GeneratedColumnMode::stored())
    }
    pub(crate) fn is_virtual(&self) -> bool {
        self.generated_when == Some(GeneratedColumnMode::r#virtual())
    }
    /// create instance
    pub fn new(
        table_name: &TableName,
        column_name: &ColumnName,
        expr: SemScalarExpr,
        generated_when: Option<GeneratedColumnMode>,
    ) -> Self {
        Self {
            table_name: table_name.clone(),
            column_name: column_name.clone(),
            expr: expr.into(),
            generated_when,
        }
    }
}

impl ColumnConstraintTrait for GeneratedColumnConstraint {
    fn kind(&self) -> ColumnConstraintKind {
        ColumnConstraintKind::Generated
    }

    fn table_name(&self) -> &TableName {
        &self.table_name
    }

    fn column_name(&self) -> &ColumnName {
        &self.column_name
    }
}

impl ColumnConstraint {
    /// create Generated variant
    pub const fn generated(value: GeneratedColumnConstraint) -> Self {
        Self::Generated(value)
    }

    /// get Generated variant
    pub const fn as_generated(&self) -> Option<&GeneratedColumnConstraint> {
        if let Self::Generated(c) = self {
            Some(c)
        } else {
            None
        }
    }
}

// Analysis owned by the semantic definitions in this module.

impl GeneratedColumnConstraint {
    pub(in crate::sem::column_constraints) fn from_ast_expression(
        context: &mut impl ParseContext,
        table: &TableName,
        column: &ColumnName,
        expression: &AstExpr,
        mode: &Option<GeneratedColumnMode>,
    ) -> Result<Self, AnalysisError> {
        Self::resolve_in(
            context,
            table,
            column,
            expression,
            mode.clone(),
            &ScalarAnalysisContext::default(),
        )
    }

    pub(crate) fn resolve_in(
        context: &mut impl ParseContext,
        table: &TableName,
        column: &ColumnName,
        expression: &AstExpr,
        mode: Option<GeneratedColumnMode>,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Self, AnalysisError> {
        let value = SemScalarExpr::from_ast_in(expression, context, scope)?;
        Ok(Self::new(table, column, value, mode))
    }
}

struct GenerationReferences<'a> {
    columns: &'a ColumnCollection,
    has_subquery: bool,
    unresolved: bool,
    generated: Option<ColumnName>,
}

impl SemanticVisitor for GenerationReferences<'_> {
    fn walk_source_column_values(&self) -> bool {
        false
    }

    fn enter_query(&mut self) {
        self.has_subquery = true;
    }

    fn expression(&mut self, expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        if let SemScalarExpr::ColumnRef(reference) = expression {
            let name = reference.get_column_name();
            match self.columns.get_column_def(name) {
                None => self.unresolved = true,
                Some(column) if column.has_generation() => self.generated = Some(name.clone()),
                Some(_) => {}
            }
        }
        Ok(())
    }
}

impl GeneratedColumnConstraint {
    pub(crate) fn validate_references(
        &self,
        columns: &ColumnCollection,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let mut references = GenerationReferences {
            columns,
            has_subquery: false,
            unresolved: false,
            generated: None,
        };
        self.expression().visit(&mut references)?;
        if references.has_subquery {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                "cannot use subquery in column generation expression",
            ))?;
            return Ok(false);
        }
        if let Some(name) = references.generated {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                &format!("cannot use generated column {name} in a generation expression"),
            ))?;
            return Ok(false);
        }
        // The declared-row resolver already reported missing columns.
        Ok(!references.unresolved)
    }
}
