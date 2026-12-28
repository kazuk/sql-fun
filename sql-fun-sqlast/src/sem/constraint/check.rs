use crate::{
    ast::{
        ColumnConstraint as AstColumnConstraint, Dialect, TableConstraint as AstTableConstraint,
    },
    catalog_objects::Table,
    names::{ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckColumnConstraint, ColumnRename, CommonType,
        ConstraintNames, ParseContext, PgBuiltInType, ScalarAnalysisContext, SemScalarExpr,
        SemanticVisitorMut, TableExpression, TableId, TruthTestExpr, problem::CheckProblem,
        traversal::ColumnRenamer,
    },
};

/// Analyzed table CHECK, including failed definitions and their applicability.
#[derive(Debug, Clone)]
pub struct CheckConstraint {
    name: ConstraintName,
    table: Option<TableId>,
    expression: Box<TableExpression>,
    no_inherit: bool,
    not_valid: bool,
    validated: bool,
    enforced: Option<bool>,
    applicable: bool,
}
impl CheckConstraint {
    pub(crate) fn rename_constraint(&mut self, name: &ConstraintName) {
        self.name = name.clone();
    }

    pub(crate) fn from_foreign_inline(check: &CheckColumnConstraint) -> Self {
        Self {
            name: check.name().unwrap_or_default().into(),
            table: None,
            expression: Box::new(check.expr().clone().into()),
            no_inherit: check.no_inherit(),
            not_valid: false,
            validated: true,
            enforced: check.enforced(),
            applicable: check.can_apply(),
        }
    }
    pub(crate) fn same_inherited_check(&self, other: &Self) -> bool {
        self.name == other.name
            && self.expression == other.expression
            && self.enforced.unwrap_or(true) == other.enforced.unwrap_or(true)
    }
    pub(crate) fn analyze_partition_detach(
        context: &mut impl ParseContext,
        id: Option<TableId>,
        table: &FullName,
        keys: &[SemScalarExpr],
        predicate: &SemScalarExpr,
        occupied: impl Fn(&str) -> bool,
    ) -> Result<Self, AnalysisError> {
        let name = if let [SemScalarExpr::ColumnRef(column)] = keys {
            ConstraintNames::available_column_constraint_name(
                context,
                table,
                column.get_column_name(),
                "check",
                occupied,
            )
        } else {
            format!("{}_check", table.local_name())
        };
        Self::analyze(context, id, &name, predicate)
    }

    pub(crate) fn analyze(
        context: &mut impl ParseContext,
        table: Option<TableId>,
        name: &str,
        expression: &SemScalarExpr,
    ) -> Result<Self, AnalysisError> {
        let mut result = Self {
            name: name.into(),
            table,
            expression: Box::new(expression.clone().into()),
            no_inherit: false,
            not_valid: false,
            validated: true,
            enforced: None,
            applicable: true,
        };
        let mut validator = CheckExpression {
            context,
            valid: true,
            placement: false,
            parameter: false,
        };
        result.expression.edit().walk(&mut validator)?;
        validator.boolean_input(result.expression.edit())?;
        result.applicable = validator.valid;
        let placement = validator.placement;
        let parameter = validator.parameter;
        if placement {
            result.reject(context, CheckProblem::ExpressionPlacement)?;
        }
        if parameter {
            result.reject(context, CheckProblem::Parameter)?;
        }
        Ok(result)
    }

    pub(crate) const fn retain_options(
        &mut self,
        no_inherit: bool,
        not_valid: bool,
        enforced: Option<bool>,
    ) {
        self.no_inherit = no_inherit;
        self.not_valid = not_valid;
        self.enforced = enforced;
    }
    pub(crate) const fn set_enforcement(&mut self, enforced: bool) {
        self.enforced = Some(enforced);
        self.validated &= enforced;
    }
    pub(crate) fn reject(
        &mut self,
        context: &mut impl ParseContext,
        problem: CheckProblem,
    ) -> Result<(), AnalysisError> {
        self.applicable = false;
        context.report_analysis_problem(AnalysisProblem::Check(problem))
    }
    pub(crate) fn reject_duplicate_name(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if context.dialect() == Dialect::sqlite() {
            todo!("SQLite repeated constraint names (#992)");
        }
        self.reject(context, CheckProblem::DuplicateName(self.name.to_string()))
    }
    pub(crate) const fn disallow(&mut self) {
        self.applicable = false;
    }
    pub(crate) const fn set_validated(&mut self, validated: bool) {
        self.validated = validated;
    }
    /// Catalog validation state; a non-enforced CHECK is unvalidated.
    /// This metadata does not establish anything about live database rows.
    pub const fn validated(&self) -> bool {
        self.validated
    }
    /// Explicit SQL name, or the empty string for an unnamed declaration.
    pub fn name(&self) -> &str {
        &self.name
    }
    // The enclosing foreign definition owns this check. A copied check must
    // never retain a binding to the local LIKE or inheritance source.
    pub(crate) const fn bind_foreign_row(&mut self) {
        self.table = None;
    }
    pub(crate) const fn bind_child(&mut self, id: TableId) {
        self.table = Some(id);
    }
    /// Local table binding, absent for foreign rows and missing targets.
    pub const fn table_id(&self) -> Option<TableId> {
        self.table
    }
    pub(crate) const fn missing_target(&mut self) {
        self.table = None;
        self.applicable = false;
    }
    /// Analyzed CHECK expression, preserving resolved and failed references.
    pub const fn expression(&self) -> &SemScalarExpr {
        self.expression.expression()
    }

    pub(super) fn retained_expression_mut(&mut self) -> &mut TableExpression {
        &mut self.expression
    }

    pub(crate) const fn retained_expression(&self) -> &TableExpression {
        &self.expression
    }
    /// Whether NO INHERIT was declared.
    pub const fn no_inherit(&self) -> bool {
        self.no_inherit
    }
    /// Whether NOT VALID was explicitly written.
    pub const fn not_valid(&self) -> bool {
        self.not_valid
    }
    /// Explicit enforcement choice; omission remains absent.
    pub const fn enforced(&self) -> Option<bool> {
        self.enforced
    }
    /// Whether this definition permits a catalog transition.
    pub const fn can_apply(&self) -> bool {
        self.applicable
    }
    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.expression.edit().walk(&mut ColumnRenamer::new(rename))
    }
    pub(crate) fn walk(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.expression.edit().walk(visitor)
    }
}

struct CheckExpression<'a, C> {
    context: &'a mut C,
    valid: bool,
    placement: bool,
    parameter: bool,
}
impl<C: ParseContext> SemanticVisitorMut for CheckExpression<'_, C> {
    fn boolean_input(&mut self, expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        if self.context.dialect() != Dialect::postgres() {
            return Ok(());
        }
        let problem = if let Some(ty) = SemScalarExpr::common_type_input(expression) {
            if ty == CommonType::unknown() {
                if let Some(literal) = expression.as_const()
                    && let Some(text) = literal.as_string()
                    && !TruthTestExpr::valid_boolean_input(text)
                {
                    Some(CheckProblem::BooleanLiteral(text.to_owned()))
                } else {
                    None
                }
            } else if !TruthTestExpr::accepts_type(&*self.context, &ty) {
                Some(CheckProblem::BooleanType)
            } else {
                None
            }
        } else {
            self.valid = false;
            return Ok(());
        };
        if let Some(problem) = problem {
            self.valid = false;
            self.context
                .report_analysis_problem(AnalysisProblem::Check(problem))?;
        } else if expression
            .get_type()
            .is_none_or(|ty| !ty.same_catalog_type(&PgBuiltInType::bool(), self.context))
        {
            *expression = SemScalarExpr::wrap_resolved_implicit_cast(
                self.context,
                &PgBuiltInType::bool(),
                expression,
            )?;
        }
        Ok(())
    }
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn enter_query(&mut self) {
        self.placement = true;
    }
    fn expression(&mut self, expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        self.valid &= expression.check_references_resolved();
        if !expression.preserves_view_rows(&*self.context) {
            self.placement = true;
        }
        if matches!(expression, SemScalarExpr::Param(_)) {
            self.parameter = true;
        }
        Ok(())
    }
}

// Analysis owned by the semantic definitions in this module.

impl CheckConstraint {
    pub(crate) fn from_ast_table_constraint(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        target: &TableName,
        table: Option<&Table>,
        alter: bool,
    ) -> Result<Self, AnalysisError> {
        let scope = if let Some(table) = table {
            ScalarAnalysisContext::declared_table(table.declared_columns(), table.id(), target)
        } else {
            ScalarAnalysisContext::default()
        };
        let mut check = Self::from_ast_expression(ast, context, &scope, alter)?;
        let name = check.name().to_owned();
        if table.is_none() {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(target))?;
            check.missing_target();
        }
        if !name.is_empty() && table.is_some_and(|table| table.has_constraint_name(&name)) {
            check.reject_duplicate_name(context)?;
        }
        Ok(check)
    }

    pub(crate) fn from_ast_expression(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
        alter: bool,
    ) -> Result<Self, AnalysisError> {
        let AstColumnConstraint::Check(syntax) = &ast.constraint() else {
            return AnalysisError::raise_unexpected_input("expected CHECK");
        };
        let expression = SemScalarExpr::from_ast_in(syntax, context, scope)?;
        let mut check = Self::analyze(
            context,
            scope.declared_table_id(),
            ast.name().as_deref().unwrap_or_default(),
            &expression,
        )?;
        check.retain_options(
            ast.extras().no_inherit(),
            ast.extras().skip_validation(),
            ast.extras().enforced(),
        );
        if ast.extras().deferrable() || ast.extras().initially_deferred() {
            check.reject(context, CheckProblem::Deferrability)?;
        }
        check.set_validated(
            ast.extras().enforced() != Some(false) && (!alter || !ast.extras().skip_validation()),
        );
        Ok(check)
    }
}
