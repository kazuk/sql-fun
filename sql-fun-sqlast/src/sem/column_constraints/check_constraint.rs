use crate::names::ConstraintName;
#[cfg(test)]
use crate::{sem::EngineFeatureValidation, sem::ParseContext, sem::ScalarAnalysisContext};

use crate::{
    ast::{Column as AstColumn, TableConstraint},
    names::{ColumnName, TableName},
    sem::{
        AnalysisError, CheckConstraint, ColumnConstraint, ColumnConstraintKind,
        ColumnConstraintTrait, ColumnRename, SemScalarExpr, SemanticVisitorMut, TableExpression,
    },
};

/// column value constraint
#[derive(Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize, Clone)]
pub struct CheckColumnConstraint {
    table_name: TableName,
    column_name: ColumnName,
    expr: TableExpression,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    analysis: Option<Box<InlineCheckAnalysis>>,
}

#[derive(Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize, Clone)]
struct InlineCheckAnalysis {
    name: ConstraintName,
    applicable: bool,
    no_inherit: bool,
    enforced: Option<bool>,
}

impl CheckColumnConstraint {
    pub(crate) fn rename_constraint(&mut self, name: &ConstraintName) {
        if let Some(a) = &mut self.analysis {
            a.name = name.clone();
        }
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
        self.expr.edit().walk(visitor)
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.table_name.rename_reference(old, new);
    }

    /// Construct an unanalyzed CHECK; `can_apply()` remains false until analysis.
    pub fn new(table_name: &TableName, column_name: &ColumnName, expr: SemScalarExpr) -> Self {
        Self {
            table_name: table_name.clone(),
            column_name: column_name.clone(),
            expr: expr.into(),
            analysis: None,
        }
    }

    pub(crate) fn from_analyzed(
        table: &TableName,
        column: &ColumnName,
        check: &CheckConstraint,
    ) -> Self {
        let mut result = Self::new(table, column, check.expression().clone());
        result.analysis = Some(Box::new(InlineCheckAnalysis {
            name: check.name().into(),
            applicable: check.can_apply(),
            no_inherit: check.no_inherit(),
            enforced: check.enforced(),
        }));
        result
    }

    /// Explicit constraint name, when supplied in analyzed SQL.
    pub fn name(&self) -> Option<&str> {
        self.analysis
            .as_ref()
            .map(|analysis| analysis.name.as_str())
            .filter(|name| !name.is_empty())
    }

    /// Whether completed CHECK analysis permits catalog application.
    /// Unanalyzed constructor values and legacy serialized values are not applicable.
    pub fn can_apply(&self) -> bool {
        self.analysis
            .as_ref()
            .is_some_and(|analysis| analysis.applicable)
    }

    /// Whether NO INHERIT was declared.
    pub fn no_inherit(&self) -> bool {
        self.analysis
            .as_ref()
            .is_some_and(|analysis| analysis.no_inherit)
    }

    /// Explicit enforcement choice; omission remains absent.
    pub fn enforced(&self) -> Option<bool> {
        if let Some(analysis) = &self.analysis {
            analysis.enforced
        } else {
            None
        }
    }

    /// get constraint expression
    pub const fn expr(&self) -> &SemScalarExpr {
        self.expr.expression()
    }

    pub(super) const fn retained_expression_mut(&mut self) -> &mut TableExpression {
        &mut self.expr
    }

    pub(crate) const fn retained_expression(&self) -> &TableExpression {
        &self.expr
    }
}

impl ColumnConstraintTrait for CheckColumnConstraint {
    fn kind(&self) -> ColumnConstraintKind {
        ColumnConstraintKind::Check
    }

    fn table_name(&self) -> &TableName {
        &self.table_name
    }

    fn column_name(&self) -> &ColumnName {
        &self.column_name
    }
}

impl ColumnConstraint {
    /// create Check variant
    pub const fn check(value: CheckColumnConstraint) -> Self {
        Self::Check(value)
    }

    /// get check variant
    pub const fn as_check(&self) -> Option<&CheckColumnConstraint> {
        if let Self::Check(c) = self {
            Some(c)
        } else {
            None
        }
    }
}

// Analysis owned by the semantic definitions in this module.

impl CheckColumnConstraint {
    #[cfg(test)]
    pub(crate) fn from_ast_legacy_inline<TContext: ParseContext>(
        ast: &TableConstraint,
        mut context: TContext,
        target: &TableName,
        column: &ColumnName,
    ) -> Result<(Self, TContext), AnalysisError> {
        context.begin_parameter_type_analysis();
        let canonical = context
            .resolve_table_name(target)
            .unwrap_or_else(|| target.clone());
        let table = context.get_table(&canonical).cloned();
        let scope = if let Some(table) = &table {
            ScalarAnalysisContext::declared_table(table.declared_columns(), table.id(), &canonical)
        } else {
            ScalarAnalysisContext::default()
        };
        let valid = EngineFeatureValidation::table_constraint(ast, &mut context, true)?;
        let result = CheckConstraint::from_ast_expression(ast, &mut context, &scope, false);
        let mut check = context.finish_analysis(result)?;
        if !valid {
            check.disallow();
        }
        Ok((Self::from_analyzed(&canonical, column, &check), context))
    }
}

impl CheckColumnConstraint {
    pub(crate) fn has_ast_column_checks(ast: &AstColumn) -> bool {
        ast.constraints().iter().any(TableConstraint::is_check)
    }
}
