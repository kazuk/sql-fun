mod ast;
mod cursor;
mod destination;
mod view_support;

pub use self::{cursor::UpdateCursor, view_support::ViewUpdateSupport};
pub(crate) use self::{cursor::UpdatePredicate, destination::UpdateDestination};
use crate::{
    ast::{ConflictClause, Dialect},
    names::{ColumnName, TableName},
    sem::{
        AccessKind, AnalysisError, AnalysisProblem, ColumnDefinition, DmlTarget, FromClause,
        ParseContext, QueryCte, ResultColumnCollection, SelectStatement, SemScalarExpr,
        TypeReference,
        cast_resolution::CastResolution,
        problem::UpdateProblemKind,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// Resolved UPDATE assignments in SQL order.
///
/// The transparent representation preserves the serialized array used by
/// `UpdateStatement` while keeping assignment construction and traversal typed.
#[derive(Debug, Default, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct UpdateAssignmentCollection(Vec<UpdateAssignment>);
impl UpdateAssignmentCollection {
    pub(crate) fn push(&mut self, assignment: UpdateAssignment) {
        self.0.push(assignment);
    }
    pub(crate) fn as_slice(&self) -> &[UpdateAssignment] {
        &self.0
    }
    pub(crate) fn validate(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.walk(&mut AssignmentChecker { context })
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for assignment in &mut self.0 {
            assignment.walk(visitor)?;
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for assignment in &self.0 {
            assignment.visit(visitor)?;
        }
        Ok(())
    }
}

/// An analyzed UPDATE, including its destination, sources and RETURNING outputs.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UpdateStatement {
    target: DmlTarget,
    assignments: UpdateAssignmentCollection,
    with: Vec<QueryCte>,
    from: FromClause,
    predicate: Option<UpdatePredicate>,
    returning: ResultColumnCollection,
    view_support: Option<ViewUpdateSupport>,
    or_conflict: Option<ConflictClause>,
    inherit: bool,
    indexed: Option<String>,
    not_indexed: bool,
}
impl UpdateStatement {
    pub(crate) fn new(
        target: &TableName,
        assignments: &UpdateAssignmentCollection,
        with: &[QueryCte],
        from: &FromClause,
        predicate: &Option<UpdatePredicate>,
        returning: &ResultColumnCollection,
    ) -> Self {
        Self {
            target: DmlTarget::Named(target.clone()),
            assignments: assignments.clone(),
            with: with.to_vec(),
            from: from.clone(),
            predicate: predicate.clone(),
            returning: returning.clone(),
            view_support: None,
            or_conflict: None,
            inherit: false,
            indexed: None,
            not_indexed: false,
        }
    }
    pub(crate) fn set_modifiers(
        &mut self,
        support: Option<&ViewUpdateSupport>,
        conflict: &Option<ConflictClause>,
        indexed: &Option<String>,
        not_indexed: bool,
        inherit: bool,
    ) {
        self.view_support = support.cloned();
        self.or_conflict = conflict.clone();
        self.indexed = indexed.clone();
        self.not_indexed = not_indexed;
        self.inherit = inherit;
    }
    /// Qualified catalog destination identity.
    pub const fn target(&self) -> &DmlTarget {
        &self.target
    }
    /// Assignments in SQL order; RHS bindings refer to the pre-update row.
    pub fn assignments(&self) -> &[UpdateAssignment] {
        self.assignments.as_slice()
    }
    /// Local WITH definitions in declaration order.
    pub fn with(&self) -> &[QueryCte] {
        &self.with
    }
    /// Bound target and FROM sources.
    pub const fn from(&self) -> &FromClause {
        &self.from
    }
    /// Resolved boolean WHERE expression; see `current_of` for positioned updates.
    pub fn predicate(&self) -> Option<&SemScalarExpr> {
        if let Some(predicate) = &self.predicate {
            predicate.as_expression()
        } else {
            None
        }
    }
    /// Positioned WHERE predicate, including an unresolved portal reference.
    /// Mutually exclusive with the ordinary boolean predicate.
    pub const fn current_of(&self) -> Option<&UpdateCursor> {
        if let Some(predicate) = &self.predicate {
            predicate.as_cursor()
        } else {
            None
        }
    }
    /// RETURNING outputs; empty when RETURNING is absent.
    pub const fn result_columns(&self) -> &ResultColumnCollection {
        &self.returning
    }
    /// Catalog decision for an ordinary view destination.
    pub const fn view_support(&self) -> Option<&ViewUpdateSupport> {
        self.view_support.as_ref()
    }
    /// Explicit SQLite conflict policy.
    pub const fn or_conflict(&self) -> Option<&ConflictClause> {
        self.or_conflict.as_ref()
    }
    /// Whether PostgreSQL descendants are included (false for ONLY).
    pub const fn includes_descendants(&self) -> bool {
        self.inherit
    }
    /// Explicit SQLite INDEXED BY name.
    pub fn indexed(&self) -> Option<&str> {
        self.indexed.as_deref()
    }
    /// Whether SQLite NOT INDEXED was specified.
    pub const fn not_indexed(&self) -> bool {
        self.not_indexed
    }
    pub(crate) fn rename_columns(&mut self, names: &[String]) {
        self.returning.rename(names);
    }
    pub(crate) fn validate_assignments(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.walk(&mut AssignmentChecker { context })
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        visitor.enter_dml();
        visitor.enter_query();
        let result = self.walk_body(visitor);
        visitor.leave_query();
        visitor.leave_dml();
        result
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        visitor.enter_dml();
        visitor.enter_query();
        let result = self.visit_body(visitor);
        visitor.leave_query();
        visitor.leave_dml();
        result
    }
    fn walk_body<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.target.walk_table(visitor);
        QueryCte::walk_all(&mut self.with, visitor)?;
        self.from.walk(visitor)?;
        if let Some(predicate) = &mut self.predicate {
            predicate.walk(visitor)?;
        }
        // PostgreSQL transforms WHERE and RETURNING before SET assignments.
        // This order matters when RETURNING resolves an unknown parameter.
        visitor.dml_returning(&mut self.returning)?;
        self.assignments.walk(visitor)
    }
    fn visit_body<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.target.visit_schema(visitor)?;
        self.target.visit_access(visitor, AccessKind::update_rows());
        visitor.access_purpose(AccessKind::update_source());
        QueryCte::visit_all(&self.with, visitor)?;
        self.from.visit(visitor)?;
        visitor.access_purpose(AccessKind::update_filter());
        if let Some(predicate) = &self.predicate {
            predicate.visit(visitor)?;
        }
        // PostgreSQL transforms WHERE and RETURNING before SET assignments.
        // This order matters when RETURNING resolves an unknown parameter.
        visitor.access_purpose(AccessKind::update_returning());
        visitor.dml_returning(&self.returning)?;
        self.assignments.visit(visitor)
    }
}

/// An UPDATE destination with its original catalog column and resolved value.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UpdateAssignment {
    column: ColumnDefinition,
    destination: SemScalarExpr,
    value: UpdateValue,
}
impl UpdateAssignment {
    pub(crate) fn new(
        column: &ColumnDefinition,
        destination: &SemScalarExpr,
        value: &UpdateValue,
    ) -> Self {
        Self {
            column: column.clone(),
            destination: destination.clone(),
            value: value.clone(),
        }
    }
    /// Original catalog definition, including generated and identity constraints.
    pub const fn column(&self) -> &ColumnDefinition {
        &self.column
    }
    /// Resolved destination column, subfield or subscript.
    pub const fn destination(&self) -> &SemScalarExpr {
        &self.destination
    }
    /// RHS expression, row-subquery output, or SQL DEFAULT.
    pub const fn value(&self) -> &UpdateValue {
        &self.value
    }
    fn walk<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.destination.walk_assignment_target(visitor)?;
        visitor.bound_definition(&mut self.column, &self.destination);
        self.value
            .walk(visitor, self.destination.get_type().as_ref())
    }
    fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        visitor.access_purpose(AccessKind::update_target());
        self.destination.visit_assignment_target(visitor)?;
        visitor.bound_definition(&self.column, &self.destination);
        visitor.access_purpose(AccessKind::update_input());
        self.value
            .visit(visitor, self.destination.get_type().as_ref())
    }
}

/// A resolved UPDATE RHS without substituting a value for DEFAULT.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum UpdateValue {
    /// SQL DEFAULT for this destination.
    Default,
    /// An ordinary scalar expression.
    Expression(Box<SemScalarExpr>),
    /// A selected output of a row-valued subquery.
    Query(Box<UpdateQueryValue>),
}
/// A row-subquery output selected by zero-based position.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UpdateQueryValue {
    query: SelectStatement,
    index: usize,
}
impl UpdateQueryValue {
    /// Full resolved subquery; analysis does not execute it.
    pub const fn query(&self) -> &SelectStatement {
        &self.query
    }
    /// Zero-based output position assigned to the destination.
    pub const fn index(&self) -> usize {
        self.index
    }
}
impl UpdateValue {
    pub(crate) const fn default_value() -> Self {
        Self::Default
    }
    pub(crate) fn expression(value: &SemScalarExpr) -> Self {
        Self::Expression(Box::new(value.clone()))
    }
    pub(crate) fn query(query: &SelectStatement, index: usize) -> Self {
        Self::Query(Box::new(UpdateQueryValue {
            query: query.clone(),
            index,
        }))
    }
    /// Whether SQL explicitly requested DEFAULT.
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }
    /// Ordinary scalar RHS, absent for DEFAULT and row-subquery outputs.
    pub const fn as_expression(&self) -> Option<&SemScalarExpr> {
        match self {
            Self::Expression(value) => Some(value),
            _ => None,
        }
    }
    /// Row-subquery output, when this RHS uses that form.
    pub const fn as_query(&self) -> Option<&UpdateQueryValue> {
        match self {
            Self::Query(value) => Some(value),
            _ => None,
        }
    }
    fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
        ty: Option<&TypeReference>,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Default => {}
            Self::Expression(value) => {
                value.walk(visitor)?;
                if let Some(ty) = ty {
                    visitor.assignment_value(value, ty)?;
                }
            }
            Self::Query(value) => {
                value.query.walk(visitor)?;
                if let Some(ty) = ty {
                    value.query.assign_update_output(visitor, value.index, ty)?;
                }
            }
        }
        Ok(())
    }
    fn visit<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        ty: Option<&TypeReference>,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Default => {}
            Self::Expression(value) => {
                value.visit(visitor)?;
                if let Some(ty) = ty {
                    visitor.assignment_value(value, ty)?;
                }
            }
            Self::Query(value) => {
                value.query.visit(visitor)?;
            }
        }
        Ok(())
    }
}
struct AssignmentChecker<'a, C> {
    context: &'a mut C,
}
impl<C: ParseContext> SemanticVisitorMut for AssignmentChecker<'_, C> {
    fn assignment_value(
        &mut self,
        value: &mut SemScalarExpr,
        ty: &TypeReference,
    ) -> Result<(), AnalysisError> {
        if self.context.dialect() == Dialect::sqlite() {
            return Ok(());
        }
        let unknown = value
            .as_const()
            .is_some_and(|c| c.is_null() || c.as_string().is_some());
        let source = value.get_type();
        let typed_source = source.as_ref().filter(|source| !unknown && *source != ty);
        let conversion = if let Some(source) = typed_source {
            self.context.get_assignment_cast(source, ty)
        } else {
            None
        };
        if let Some(source) = typed_source
            && conversion.is_none()
        {
            self.context
                .report_analysis_problem(AnalysisProblem::update(
                    UpdateProblemKind::assignment_type(),
                    &format!("cannot assign {source} to {ty}"),
                ))?;
        }
        if (source.is_some() || unknown)
            && source.as_ref() != Some(ty)
            && !value.needs_type_inference()
        {
            *value = SemScalarExpr::implicit_cast_with_conversion(
                self.context,
                ty,
                value,
                conversion.as_ref(),
            )?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod test_assignment_cast_nullability {
    use crate::{
        sem::{PgBuiltInType, SemScalarExpr},
        test_helpers::cast_catalog::analyze_with_nullable_assignment,
    };

    #[rstest::rstest]
    #[case::known_operand("UPDATE items SET label = id")]
    #[case::parameter_operand("UPDATE items SET label = $1::integer")]
    fn nullable_assignment_conversion_is_retained(#[case] sql: &str) {
        let statement = analyze_with_nullable_assignment(sql);
        let value = statement.as_update().unwrap().assignments()[0]
            .value()
            .as_expression()
            .unwrap();
        assert!(matches!(value, SemScalarExpr::ImplicitCast(_)));
        assert_eq!(value.get_type(), Some(PgBuiltInType::text()));
        assert_eq!(value.is_not_null(), Some(false));
    }
}

impl UpdateStatement {
    pub(crate) fn resolved_column(
        column: &ColumnName,
        index: Option<usize>,
        skip: usize,
        update: &Self,
    ) -> Option<ColumnDefinition> {
        let columns = update.result_columns();
        let result = if let Some(index) = index {
            columns.get_column_at(index)
        } else {
            columns.get_column_with_skip_count(column, skip)
        };
        result.map(|column| column.create_column_definition())
    }
}

crate::sem::definition::definition_struct!(UpdateStatement {
    plain: [target, or_conflict, inherit, indexed, not_indexed],
    nested: [assignments, with, from, predicate, returning],
    analysis: [view_support],
});
crate::sem::definition::definition_struct!(UpdateAssignment {
    plain: [],
    nested: [destination, value],
    analysis: [column],
});
crate::sem::definition::definition_struct!(UpdateQueryValue {
    plain: [index],
    nested: [query],
    analysis: [],
});

crate::sem::definition::definition_newtype!(UpdateAssignmentCollection);

crate::sem::definition::definition_enum!(UpdateValue {
    plain: [],
    nested: [Expression, Query],
    transparent: [],
    unit: [Default],
});
