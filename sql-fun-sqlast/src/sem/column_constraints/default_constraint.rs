use crate::{
    ast::Expr as AstExpr,
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, ColumnConstraint, ColumnConstraintKind, ColumnConstraintTrait, ColumnRename,
        ParseContext, ScalarAnalysisContext, SemScalarExpr,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// default constraint
#[derive(Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize, Clone)]
pub struct DefaultColumnConstraint {
    table_name: TableName,
    column_name: ColumnName,
    expr: SemScalarExpr,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sequence_references: Vec<FullName>,
}

impl DefaultColumnConstraint {
    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            rename.rename_name(&mut self.column_name);
        }
    }

    pub(super) fn rename_expression(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.expr.walk(visitor)
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.table_name.rename_reference(old, new);
    }

    /// Canonical sequence references bound during default expression analysis.
    pub fn sequence_references(&self) -> &[FullName] {
        &self.sequence_references
    }

    pub(crate) fn bind_serial_sequence(&mut self, sequence: FullName) {
        self.sequence_references = vec![sequence];
    }

    pub(crate) fn visit_alter_references(
        &self,
        visitor: &mut impl SemanticVisitor,
        relation: Option<(&FullName, bool)>,
    ) -> Result<(), AnalysisError> {
        if let Some((name, view)) = relation {
            visitor.schema_column(name, view, &self.column_name)?;
        }
        self.expr.visit(visitor)
    }

    pub(crate) fn rekey_sequence_reference(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<(), AnalysisError> {
        for reference in &mut self.sequence_references {
            if reference == old {
                reference.clone_from(new);
            }
        }
        self.expr.walk(&mut DefaultSequenceRekey { old, new })
    }

    /// get default value expression
    pub const fn expr(&self) -> &SemScalarExpr {
        &self.expr
    }
}

impl DefaultColumnConstraint {
    /// create instance
    pub fn new(table_name: &TableName, column_name: &ColumnName, expr: SemScalarExpr) -> Self {
        Self {
            table_name: table_name.clone(),
            column_name: column_name.clone(),
            expr,
            sequence_references: Vec::new(),
        }
    }
}

impl ColumnConstraintTrait for DefaultColumnConstraint {
    fn kind(&self) -> ColumnConstraintKind {
        ColumnConstraintKind::Default
    }

    fn table_name(&self) -> &TableName {
        &self.table_name
    }

    fn column_name(&self) -> &ColumnName {
        &self.column_name
    }
}

impl ColumnConstraint {
    /// create Default variant
    pub const fn default(value: DefaultColumnConstraint) -> Self {
        Self::Default(value)
    }

    /// get Default variant
    pub const fn as_default(&self) -> Option<&DefaultColumnConstraint> {
        if let Self::Default(c) = self {
            Some(c)
        } else {
            None
        }
    }
}

// Analysis owned by the semantic definitions in this module.

impl DefaultColumnConstraint {
    pub(in crate::sem) fn from_ast_expression(
        context: &mut impl ParseContext,
        table: &TableName,
        column: &ColumnName,
        expression: &AstExpr,
    ) -> Result<Self, AnalysisError> {
        let expr =
            SemScalarExpr::from_ast_in(expression, context, &ScalarAnalysisContext::default())?;
        Self::from_analyzed_expression(table, column, expr)
    }

    fn from_analyzed_expression(
        table: &TableName,
        column: &ColumnName,
        expr: SemScalarExpr,
    ) -> Result<Self, AnalysisError> {
        let mut references = DefaultReferences::default();
        expr.visit(&mut references)?;
        let mut default = Self::new(table, column, expr);
        default.sequence_references = references.0;
        Ok(default)
    }
}

#[derive(Default)]
struct DefaultReferences(Vec<FullName>);

impl SemanticVisitor for DefaultReferences {
    fn schema_sequence(&mut self, name: &FullName) -> Result<(), AnalysisError> {
        if !self.0.contains(name) {
            self.0.push(name.clone());
        }
        Ok(())
    }
}

struct DefaultSequenceRekey<'a> {
    old: &'a FullName,
    new: &'a FullName,
}

impl SemanticVisitorMut for DefaultSequenceRekey<'_> {
    fn expression(&mut self, expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        match expression {
            SemScalarExpr::TypeCast(cast) => cast.rekey_sequence_reference(self.old, self.new),
            SemScalarExpr::ImplicitCast(cast) => cast.rekey_sequence_reference(self.old, self.new),
            _ => {}
        }
        Ok(())
    }
}
