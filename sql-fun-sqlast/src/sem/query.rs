//! Clause structure retained after name resolution.

mod ast;

pub(crate) use self::ast::ClauseBinding;

use crate::sem::OperatorLookupService;
use crate::{
    ast::Dialect,
    names::{AliasName, ColumnName, FullName, OperatorName, TableName},
    sem::{
        AccessKind, AnalysisError, AnalysisProblem, ArithExpr, BinaryOperatorDefinition,
        CteStatement, InputTypeConstraint, InsertTarget, OperatorDefinition, OperatorIdentity,
        ParseContext, QueryProblem, ResultColumnCollection, SelectStatement, SemScalarExpr,
        TypeReference,
        operators::BinaryCastCandidate,
        parameter_resolution::{ParameterResolution, Signature},
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// The completed outcome of resolving a clause name.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum QueryNameResolution {
    /// Reference to a window definition in the current query.
    WindowAlias(usize),
    /// Reference to a FROM source.
    SourceAlias(AliasName),
    /// An operator name found in the catalog (overload selection is separate).
    Operator(OperatorName),
    /// Reference to a function definition, independently of overload selection.
    Function(FullName),
    /// Reference to a catalog type.
    Type(TypeReference),
    /// SQLite cast names denote affinity, independently of a type catalog.
    Affinity(String),
    /// Lookup found no definition.
    NotFound,
    /// Lookup found more than one applicable definition.
    Ambiguous,
}
impl QueryNameResolution {
    pub(crate) fn visit_type<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Self::Type(reference) = self {
            visitor.schema_type(reference)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if let Self::Type(reference) = self {
            reference.rename_relation(old, new);
        }
    }

    pub(crate) const fn function_identity(&self) -> Option<&FullName> {
        if let Self::Function(name) = self {
            Some(name)
        } else {
            None
        }
    }

    pub(crate) fn type_reference(value: &TypeReference) -> Self {
        Self::Type(value.clone())
    }
    pub(crate) fn affinity(value: &str) -> Self {
        Self::Affinity(value.to_owned())
    }

    pub(crate) fn function(name: &FullName) -> Self {
        Self::Function(name.clone())
    }
    pub(crate) const fn window(index: usize) -> Self {
        Self::WindowAlias(index)
    }
    pub(crate) fn source(alias: &AliasName) -> Self {
        Self::SourceAlias(alias.clone())
    }
    pub(crate) fn operator(operator: &OperatorName) -> Self {
        Self::Operator(operator.clone())
    }
    pub(crate) const fn not_found() -> Self {
        Self::NotFound
    }
    pub(crate) const fn ambiguous() -> Self {
        Self::Ambiguous
    }
    pub(crate) const fn window_index(&self) -> Option<usize> {
        match self {
            Self::WindowAlias(index) => Some(*index),
            _ => None,
        }
    }
    pub(crate) fn reference_problem(&self, name: &str) -> Option<QueryProblem> {
        match self {
            Self::NotFound => Some(QueryProblem::reference_not_found(name)),
            Self::Ambiguous => Some(QueryProblem::ambiguous_reference(name)),
            _ => None,
        }
    }
    /// Whether name lookup succeeded; operator/function overload selection is separate.
    pub const fn is_resolved(&self) -> bool {
        !matches!(self, Self::NotFound | Self::Ambiguous)
    }
}

/// A clause name together with its completed binding outcome.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueryName {
    name: String,
    resolution: QueryNameResolution,
}
impl QueryName {
    pub(crate) fn new(name: &str, resolution: QueryNameResolution) -> Self {
        Self {
            name: name.to_owned(),
            resolution,
        }
    }
    /// Original SQL name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Recorded binding; no further lookup is required to inspect it.
    pub const fn resolution(&self) -> &QueryNameResolution {
        &self.resolution
    }
}

#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
enum OrderingResolution {
    Ineligible,
    // Preserve the original optional identity representation for existing outcomes.
    #[default]
    #[serde(untagged)]
    Unresolved,
    #[serde(untagged)]
    Eligible(Box<OperatorIdentity>),
}

impl OrderingResolution {
    const fn unresolved() -> Self {
        Self::Unresolved
    }

    fn resolve(
        expression: &SemScalarExpr,
        context: &mut impl ParseContext,
        name: &OperatorName,
        overloads: &[BinaryOperatorDefinition],
    ) -> Result<Self, AnalysisError> {
        let outcome = Self::select(expression, context, overloads);
        outcome.report_problem(context, name)?;
        Ok(outcome)
    }

    fn select(
        expression: &SemScalarExpr,
        context: &impl ParseContext,
        overloads: &[BinaryOperatorDefinition],
    ) -> Self {
        let Some(key) = expression.get_type() else {
            return Self::Unresolved;
        };
        let Some(identity) =
            BinaryCastCandidate::selected_declaration(context, overloads, &key, &key)
        else {
            return Self::Unresolved;
        };
        if OperatorLookupService::new(context).supports_ordering(&identity, &key) {
            Self::Eligible(Box::new(identity))
        } else {
            Self::Ineligible
        }
    }

    fn report_problem(
        &self,
        context: &mut impl ParseContext,
        name: &OperatorName,
    ) -> Result<(), AnalysisError> {
        if *self == Self::Ineligible {
            context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::invalid_ordering_operator(&name.to_string()),
            ))?;
        }
        Ok(())
    }

    fn identity(&self) -> Option<&OperatorIdentity> {
        match self {
            Self::Eligible(identity) => Some(identity),
            _ => None,
        }
    }
}

/// Ordering expression and its SQL ordering modifiers.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueryOrder {
    expression: SemScalarExpr,
    descending: Option<bool>,
    nulls_first: Option<bool>,
    using: Option<ResolvedOperator>,
    #[serde(default)]
    ordering: OrderingResolution,
}
impl QueryOrder {
    pub(crate) const fn new(
        expression: SemScalarExpr,
        descending: Option<bool>,
        nulls_first: Option<bool>,
    ) -> Self {
        Self {
            expression,
            descending,
            nulls_first,
            using: None,
            ordering: OrderingResolution::unresolved(),
        }
    }
    pub(crate) fn finalize_ordering(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let Some(binding) = &self.using
            && let Some(overloads) = &binding.application_overloads
        {
            self.ordering =
                OrderingResolution::resolve(&self.expression, context, &binding.name, overloads)?;
        }
        Ok(())
    }

    /// Resolved ordering expression.
    pub const fn expression(&self) -> &SemScalarExpr {
        &self.expression
    }
    /// Explicit direction, if supplied.
    pub const fn descending(&self) -> Option<bool> {
        self.descending
    }
    /// Explicit null ordering, if supplied.
    pub const fn nulls_first(&self) -> Option<bool> {
        self.nulls_first
    }
    /// Resolved USING operator name, if supplied.
    pub const fn using(&self) -> Option<&ResolvedOperator> {
        self.using.as_ref()
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.expression.walk(visitor)?;
        if let Some(operator) = &self.using {
            visitor.order_operator(&self.expression, operator)?;
            visitor.finalize_order(self)?;
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.expression.visit(visitor)?;
        if let Some(operator) = &self.using {
            visitor.order_operator(&self.expression, operator)?;
            if let Some(identity) = self.ordering.identity() {
                visitor.operator_overload(identity);
            }
        }
        Ok(())
    }
}

/// Recursive grouping structure, including empty grouping sets.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum QueryGrouping {
    /// Ordinary grouping expression.
    Expression(Box<SemScalarExpr>),
    /// Empty grouping set.
    Empty,
    /// ROLLUP.
    Rollup(Vec<Self>),
    /// CUBE.
    Cube(Vec<Self>),
    /// GROUPING SETS.
    Sets(Vec<Self>),
    /// Parenthesized group.
    Simple(Vec<Self>),
}
impl QueryGrouping {
    pub(crate) fn expression(expression: SemScalarExpr) -> Self {
        Self::Expression(Box::new(expression))
    }
    pub(crate) const fn empty() -> Self {
        Self::Empty
    }
    pub(crate) const fn rollup(groups: Vec<Self>) -> Self {
        Self::Rollup(groups)
    }
    pub(crate) const fn cube(groups: Vec<Self>) -> Self {
        Self::Cube(groups)
    }
    pub(crate) const fn sets(groups: Vec<Self>) -> Self {
        Self::Sets(groups)
    }
    pub(crate) const fn simple(groups: Vec<Self>) -> Self {
        Self::Simple(groups)
    }
    fn walk<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        match self {
            Self::Expression(expression) => expression.walk(visitor),
            Self::Empty => Ok(()),
            Self::Rollup(groups)
            | Self::Cube(groups)
            | Self::Sets(groups)
            | Self::Simple(groups) => {
                for group in groups {
                    group.walk(visitor)?;
                }
                Ok(())
            }
        }
    }
    fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        match self {
            Self::Expression(expression) => expression.visit(visitor),
            Self::Empty => Ok(()),
            Self::Rollup(groups)
            | Self::Cube(groups)
            | Self::Sets(groups)
            | Self::Simple(groups) => {
                for group in groups {
                    group.visit(visitor)?;
                }
                Ok(())
            }
        }
    }
}

/// A window-frame boundary.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum QueryFrameBound {
    /// UNBOUNDED PRECEDING.
    UnboundedPreceding,
    /// An offset PRECEDING.
    Preceding(SemScalarExpr),
    /// CURRENT ROW.
    CurrentRow,
    /// An offset FOLLOWING.
    Following(SemScalarExpr),
    /// UNBOUNDED FOLLOWING.
    UnboundedFollowing,
}
impl QueryFrameBound {
    pub(crate) const fn unbounded_preceding() -> Self {
        Self::UnboundedPreceding
    }
    pub(crate) const fn preceding(value: SemScalarExpr) -> Self {
        Self::Preceding(value)
    }
    pub(crate) const fn current_row() -> Self {
        Self::CurrentRow
    }
    pub(crate) const fn following(value: SemScalarExpr) -> Self {
        Self::Following(value)
    }
    pub(crate) const fn unbounded_following() -> Self {
        Self::UnboundedFollowing
    }
    fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
        mode: &str,
        order: &[QueryOrder],
        reference: Option<&QueryName>,
    ) -> Result<(), AnalysisError> {
        if let Self::Preceding(value) | Self::Following(value) = self {
            value.walk(visitor)?;
            visitor.frame_offset(value, mode, order, reference);
        }
        Ok(())
    }
    fn visit<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        mode: &str,
        order: &[QueryOrder],
        reference: Option<&QueryName>,
    ) -> Result<(), AnalysisError> {
        if let Self::Preceding(value) | Self::Following(value) = self {
            value.visit(visitor)?;
            visitor.frame_offset(value, mode, order, reference);
        }
        Ok(())
    }
}

/// A retained window frame. Frame legality checking is independent of name binding.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueryFrame {
    mode: String,
    start: QueryFrameBound,
    end: Option<QueryFrameBound>,
    exclusion: Option<String>,
}
impl QueryFrame {
    pub(crate) fn new(
        mode: &str,
        start: QueryFrameBound,
        end: Option<QueryFrameBound>,
        exclusion: Option<String>,
    ) -> Self {
        Self {
            mode: mode.to_owned(),
            start,
            end,
            exclusion,
        }
    }
    /// Frame mode: ROWS, RANGE, or GROUPS.
    pub fn mode(&self) -> &str {
        &self.mode
    }
    /// Starting bound.
    pub const fn start(&self) -> &QueryFrameBound {
        &self.start
    }
    /// Ending bound, when explicitly supplied.
    pub const fn end(&self) -> Option<&QueryFrameBound> {
        self.end.as_ref()
    }
    /// Explicit exclusion.
    pub fn exclusion(&self) -> Option<&str> {
        self.exclusion.as_deref()
    }
}

/// Named or inline window specification, with explicit reference resolution.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueryWindow {
    name: Option<String>,
    reference: Option<QueryName>,
    reference_only: bool,
    partition: Vec<SemScalarExpr>,
    order: Vec<QueryOrder>,
    frame: Option<QueryFrame>,
}
impl QueryWindow {
    pub(crate) fn ordering_type(
        &self,
        inherited: &[Option<TypeReference>],
    ) -> Option<TypeReference> {
        match self.order.as_slice() {
            [order] => order.expression.get_type(),
            [] => {
                let index = self.reference.as_ref()?.resolution.window_index()?;
                inherited.get(index)?.clone()
            }
            _ => None,
        }
    }

    pub(crate) const fn new(
        name: Option<String>,
        reference: Option<QueryName>,
        reference_only: bool,
        partition: Vec<SemScalarExpr>,
        order: Vec<QueryOrder>,
        frame: Option<QueryFrame>,
    ) -> Self {
        Self {
            name,
            reference,
            reference_only,
            partition,
            order,
            frame,
        }
    }
    /// Window definition name, if this declares one.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    /// Completed resolution of a referenced window.
    pub const fn reference(&self) -> Option<&QueryName> {
        self.reference.as_ref()
    }
    /// Whether this is OVER name rather than an inline specification.
    pub const fn reference_only(&self) -> bool {
        self.reference_only
    }
    /// Partition expressions.
    pub fn partition(&self) -> &[SemScalarExpr] {
        &self.partition
    }
    /// Local ordering expressions.
    pub fn order(&self) -> &[QueryOrder] {
        &self.order
    }
    /// Local frame specification.
    pub const fn frame(&self) -> Option<&QueryFrame> {
        self.frame.as_ref()
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for expression in &mut self.partition {
            expression.walk(visitor)?;
        }
        for order in &mut self.order {
            order.walk(visitor)?;
        }
        if let Some(frame) = &mut self.frame {
            frame
                .start
                .walk(visitor, &frame.mode, &self.order, self.reference.as_ref())?;
            if let Some(end) = &mut frame.end {
                end.walk(visitor, &frame.mode, &self.order, self.reference.as_ref())?;
            }
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for expression in &self.partition {
            expression.visit(visitor)?;
        }
        for order in &self.order {
            order.visit(visitor)?;
        }
        if let Some(frame) = &self.frame {
            frame
                .start
                .visit(visitor, &frame.mode, &self.order, self.reference.as_ref())?;
            if let Some(end) = &frame.end {
                end.visit(visitor, &frame.mode, &self.order, self.reference.as_ref())?;
            }
        }
        Ok(())
    }
}

/// SELECT-specific clauses, separate from query-wide trailing clauses.
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SelectClauses {
    distinct: Option<Vec<SemScalarExpr>>,
    group: Vec<QueryGrouping>,
    group_distinct: bool,
    having: Option<SemScalarExpr>,
    windows: Vec<QueryWindow>,
    into: Option<SelectDestination>,
}
impl SelectClauses {
    pub(crate) fn set_destination(&mut self, destination: Option<SelectDestination>) {
        self.into = destination;
    }
    /// SELECT INTO destination declaration; this defines a name rather than referencing a source.
    pub const fn destination(&self) -> Option<&SelectDestination> {
        self.into.as_ref()
    }

    pub(crate) const fn new(
        distinct: Option<Vec<SemScalarExpr>>,
        group: Vec<QueryGrouping>,
        group_distinct: bool,
        having: Option<SemScalarExpr>,
        windows: Vec<QueryWindow>,
    ) -> Self {
        Self {
            distinct,
            group,
            group_distinct,
            having,
            windows,
            into: None,
        }
    }
    /// DISTINCT ON expressions, empty for plain DISTINCT, absent for ALL.
    pub const fn distinct(&self) -> Option<&Vec<SemScalarExpr>> {
        self.distinct.as_ref()
    }
    /// Structured grouping.
    pub fn group(&self) -> &[QueryGrouping] {
        &self.group
    }
    /// Whether GROUP BY DISTINCT was specified.
    pub const fn group_distinct(&self) -> bool {
        self.group_distinct
    }
    /// Resolved HAVING predicate.
    pub const fn having(&self) -> Option<&SemScalarExpr> {
        self.having.as_ref()
    }
    /// Named window definitions.
    pub fn windows(&self) -> &[QueryWindow] {
        &self.windows
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(distinct) = &mut self.distinct {
            for expression in distinct {
                expression.walk(visitor)?;
            }
        }
        for group in &mut self.group {
            group.walk(visitor)?;
        }
        if let Some(having) = &mut self.having {
            having.walk(visitor)?;
            visitor.predicate(having);
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        visitor.access_purpose(AccessKind::select_distinct());
        if let Some(distinct) = &self.distinct {
            if distinct.is_empty() {
                visitor.distinct_outputs();
            }
            for expression in distinct {
                expression.visit(visitor)?;
            }
        }
        visitor.access_purpose(AccessKind::select_grouping());
        for group in &self.group {
            group.visit(visitor)?;
        }
        visitor.access_purpose(AccessKind::select_group_filter());
        if let Some(having) = &self.having {
            having.visit(visitor)?;
            visitor.predicate(having);
        }
        Ok(())
    }
    pub(crate) fn walk_windows<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for window in &mut self.windows {
            window.walk(visitor)?;
            visitor.window_definition(window);
        }
        Ok(())
    }
    pub(crate) fn visit_windows<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        visitor.access_purpose(AccessKind::select_window());
        for window in &self.windows {
            window.visit(visitor)?;
            visitor.window_definition(window);
        }
        Ok(())
    }
}

/// Function-specific SQL modifiers, retained independently of overload resolution.
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunctionModifiers {
    distinct: bool,
    star: bool,
    variadic: bool,
    within_group: bool,
    within_order: Vec<QueryOrder>,
    order: Vec<QueryOrder>,
    filter: Option<SemScalarExpr>,
    over: Option<QueryWindow>,
}
impl FunctionModifiers {
    pub(crate) fn new(
        within_order: Vec<QueryOrder>,
        order: Vec<QueryOrder>,
        filter: Option<SemScalarExpr>,
        over: Option<QueryWindow>,
    ) -> Self {
        Self {
            within_order,
            order,
            filter,
            over,
            ..Self::default()
        }
    }
    pub(crate) const fn set_flags(
        &mut self,
        distinct: bool,
        star: bool,
        variadic: bool,
        within_group: bool,
    ) {
        self.distinct = distinct;
        self.star = star;
        self.variadic = variadic;
        self.within_group = within_group;
    }
    /// DISTINCT arguments.
    pub const fn distinct(&self) -> bool {
        self.distinct
    }
    /// Star argument, such as count(*).
    pub const fn star(&self) -> bool {
        self.star
    }
    /// Explicit VARIADIC argument.
    pub const fn variadic(&self) -> bool {
        self.variadic
    }
    /// WITHIN GROUP was specified.
    pub const fn within_group(&self) -> bool {
        self.within_group
    }
    /// Aggregate FILTER predicate.
    pub const fn filter(&self) -> Option<&SemScalarExpr> {
        self.filter.as_ref()
    }
    /// Resolved OVER specification.
    pub const fn over(&self) -> Option<&QueryWindow> {
        self.over.as_ref()
    }
    /// Aggregate argument ordering.
    pub fn order(&self) -> &[QueryOrder] {
        &self.order
    }
    /// WITHIN GROUP ordering.
    pub fn within_order(&self) -> &[QueryOrder] {
        &self.within_order
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for order in &mut self.order {
            order.walk(visitor)?;
        }
        for order in &mut self.within_order {
            order.walk(visitor)?;
        }
        if let Some(filter) = &mut self.filter {
            filter.walk(visitor)?;
            visitor.predicate(filter);
        }
        if let Some(over) = &mut self.over {
            over.walk(visitor)?;
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for order in &self.order {
            order.visit(visitor)?;
        }
        for order in &self.within_order {
            order.visit(visitor)?;
        }
        if let Some(filter) = &self.filter {
            filter.visit(visitor)?;
            visitor.predicate(filter);
        }
        if let Some(over) = &self.over {
            over.visit(visitor)?;
        }
        Ok(())
    }
}

/// A locking clause with resolved source references.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueryLock {
    relations: Vec<QueryName>,
    strength: Option<String>,
    wait: Option<String>,
}
impl QueryLock {
    pub(crate) const fn new(
        relations: Vec<QueryName>,
        strength: Option<String>,
        wait: Option<String>,
    ) -> Self {
        Self {
            relations,
            strength,
            wait,
        }
    }
    /// Explicitly named lock targets and their binding outcomes.
    pub fn relations(&self) -> &[QueryName] {
        &self.relations
    }
    /// Requested lock strength.
    pub fn strength(&self) -> Option<&str> {
        self.strength.as_deref()
    }
    /// Requested wait policy.
    pub fn wait(&self) -> Option<&str> {
        self.wait.as_deref()
    }
}

/// A query boundary owning local WITH definitions and trailing clauses.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SemanticQuery {
    with: Vec<QueryCte>,
    recursive: bool,
    body: SelectStatement,
    order: Vec<QueryOrder>,
    limit: Option<SemScalarExpr>,
    offset: Option<SemScalarExpr>,
    with_ties: bool,
    set_all: bool,
    locks: Vec<QueryLock>,
}
impl SemanticQuery {
    pub(crate) const fn new(
        with: Vec<QueryCte>,
        recursive: bool,
        body: SelectStatement,
        order: Vec<QueryOrder>,
        limit: Option<SemScalarExpr>,
        offset: Option<SemScalarExpr>,
    ) -> Self {
        Self {
            with,
            recursive,
            body,
            order,
            limit,
            offset,
            with_ties: false,
            set_all: false,
            locks: Vec::new(),
        }
    }
    pub(crate) fn set_modifiers(&mut self, with_ties: bool, set_all: bool, locks: Vec<QueryLock>) {
        self.with_ties = with_ties;
        self.set_all = set_all;
        self.locks = locks;
    }
    /// Local WITH entries, in declaration order.
    pub fn with(&self) -> &[QueryCte] {
        &self.with
    }
    /// Whether WITH RECURSIVE was specified.
    pub const fn recursive(&self) -> bool {
        self.recursive
    }
    /// Query body; trailing clauses are owned by this boundary.
    pub const fn body(&self) -> &SelectStatement {
        &self.body
    }
    pub(crate) const fn body_mut(&mut self) -> &mut SelectStatement {
        &mut self.body
    }
    /// Query ordering.
    pub fn order(&self) -> &[QueryOrder] {
        &self.order
    }
    /// LIMIT or FETCH expression.
    pub const fn limit(&self) -> Option<&SemScalarExpr> {
        self.limit.as_ref()
    }
    /// OFFSET expression.
    pub const fn offset(&self) -> Option<&SemScalarExpr> {
        self.offset.as_ref()
    }
    /// FETCH WITH TIES.
    pub const fn with_ties(&self) -> bool {
        self.with_ties
    }
    /// ALL modifier on this boundary's set operation.
    pub const fn set_all(&self) -> bool {
        self.set_all
    }
    /// Locking clauses.
    pub fn locks(&self) -> &[QueryLock] {
        &self.locks
    }
    pub(crate) fn walk_assigned<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
        targets: &[InsertTarget],
    ) -> Result<(), AnalysisError> {
        QueryCte::walk_all(&mut self.with, visitor)?;
        self.body.walk_body_assigned(visitor, targets)?;
        for order in &mut self.order {
            order.walk(visitor)?;
        }
        if let Some(limit) = &mut self.limit {
            limit.walk(visitor)?;
            visitor.row_count(limit);
        }
        if let Some(offset) = &mut self.offset {
            offset.walk(visitor)?;
            visitor.row_count(offset);
        }
        Ok(())
    }
    pub(crate) fn visit_assigned<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        targets: &[InsertTarget],
    ) -> Result<(), AnalysisError> {
        QueryCte::visit_all(&self.with, visitor)?;
        self.body.visit_body_assigned(visitor, targets)?;
        visitor.access_purpose(AccessKind::select_ordering());
        for order in &self.order {
            order.visit(visitor)?;
        }
        visitor.access_purpose(AccessKind::select_limit());
        if let Some(limit) = &self.limit {
            limit.visit(visitor)?;
            visitor.row_count(limit);
        }
        visitor.access_purpose(AccessKind::select_offset());
        if let Some(offset) = &self.offset {
            offset.visit(visitor)?;
            visitor.row_count(offset);
        }
        Ok(())
    }
}

/// VALUES retains every row independently of result-type unification.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SemanticValues {
    rows: Vec<Vec<SemScalarExpr>>,
    columns: ResultColumnCollection,
}
impl SemanticValues {
    pub(crate) fn assign_update_output<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
        index: usize,
        ty: &TypeReference,
    ) -> Result<(), AnalysisError> {
        for row in &mut self.rows {
            if let Some(value) = row.get_mut(index) {
                visitor.assignment_value(value, ty)?;
            }
        }
        self.columns.assign_update_output(visitor, index, ty)
    }

    pub(crate) fn new(rows: Vec<Vec<SemScalarExpr>>) -> Self {
        let mut columns = ResultColumnCollection::default();
        if let Some(first) = rows.first() {
            for (index, value) in first.iter().enumerate() {
                columns.push_column(
                    &ColumnName::from(format!("column{}", index + 1).as_str()),
                    value,
                );
            }
        }
        Self { rows, columns }
    }
    /// Resolved rows, including parameters outside the first row.
    pub fn rows(&self) -> &[Vec<SemScalarExpr>] {
        &self.rows
    }
    pub(crate) const fn columns(&self) -> &ResultColumnCollection {
        &self.columns
    }
    pub(crate) fn rename(&mut self, names: &[String]) {
        self.columns.rename(names);
    }
    pub(crate) fn walk_assigned<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
        targets: &[InsertTarget],
    ) -> Result<(), AnalysisError> {
        for (row_index, row) in self.rows.iter_mut().enumerate() {
            for (index, value) in row.iter_mut().enumerate() {
                value.walk(visitor)?;
                if let Some(target) = targets.get(index) {
                    visitor.assignment(value, target)?;
                }
                if row_index == 0 {
                    let column = self
                        .columns
                        .get_column_at(index)
                        .expect("VALUES output position");
                    let name = column.column_name().as_ref().map_or("", ColumnName::as_str);
                    visitor.output(name, value);
                    self.columns.refresh_value(index, value);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn visit_assigned<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        targets: &[InsertTarget],
    ) -> Result<(), AnalysisError> {
        for row in &self.rows {
            for (index, value) in row.iter().enumerate() {
                value.visit(visitor)?;
                if let Some(target) = targets.get(index) {
                    visitor.assignment(value, target)?;
                }
                if let Some(column) = self.columns.get_column_at(index) {
                    let name = column.column_name().as_ref().map_or("", ColumnName::as_str);
                    visitor.values_output(index, name, value);
                }
            }
        }
        Ok(())
    }
}

/// A local CTE definition, preserving declaration order and materialization choice.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueryCte {
    name: String,
    columns: Vec<String>,
    materialized: Option<bool>,
    statement: CteStatement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resolution_order: Option<usize>,
}
impl QueryCte {
    pub(crate) fn new(
        name: &str,
        columns: Vec<String>,
        materialized: Option<bool>,
        statement: CteStatement,
    ) -> Self {
        Self {
            name: name.to_owned(),
            columns,
            materialized,
            statement,
            resolution_order: None,
        }
    }

    pub(crate) const fn set_resolution_order(&mut self, order: Option<usize>) {
        self.resolution_order = order;
    }

    pub(crate) fn walk_all<V: SemanticVisitorMut>(
        entries: &mut [Self],
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if visitor.cte_dependency_order()
            && entries.iter().any(|entry| entry.resolution_order.is_some())
        {
            let mut ordered: Vec<_> = entries.iter_mut().collect();
            ordered.sort_by_key(|entry| entry.resolution_order);
            for entry in ordered {
                entry.walk(visitor)?;
            }
        } else {
            for entry in entries {
                entry.walk(visitor)?;
            }
        }
        Ok(())
    }

    pub(crate) fn visit_all<V: SemanticVisitor>(
        entries: &[Self],
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if visitor.cte_dependency_order()
            && entries.iter().any(|entry| entry.resolution_order.is_some())
        {
            let mut ordered: Vec<_> = entries.iter().collect();
            ordered.sort_by_key(|entry| entry.resolution_order);
            for entry in ordered {
                entry.visit(visitor)?;
            }
        } else {
            for entry in entries {
                entry.visit(visitor)?;
            }
        }
        Ok(())
    }

    /// Declared name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Explicit column aliases.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }
    /// Explicit materialization choice.
    pub const fn materialized(&self) -> Option<bool> {
        self.materialized
    }
    /// Resolved statement.
    pub const fn statement(&self) -> &CteStatement {
        &self.statement
    }
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(columns) = self.statement.result_columns() {
            visitor.source_outputs(&columns.names());
        }
        self.statement.walk(visitor)?;
        visitor.cte(&self.name);
        if let Some(columns) = self.statement.result_columns() {
            visitor.cte_columns(&self.name, &columns.names());
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(columns) = self.statement.result_columns() {
            visitor.enter_cte(&self.name, &columns.names());
            visitor.source_outputs(&columns.names());
        }
        self.statement.visit(visitor)?;
        visitor.cte(&self.name);
        if let Some(columns) = self.statement.result_columns() {
            visitor.cte_columns(&self.name, &columns.names());
        }
        Ok(())
    }
}

/// An operator-name lookup and the candidates it identified before type inference.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ResolvedOperator {
    name: OperatorName,
    resolution: QueryNameResolution,
    signatures: Vec<Signature>,
    #[serde(skip)]
    application_overloads: Option<Vec<BinaryOperatorDefinition>>,
}
impl ResolvedOperator {
    pub(crate) fn canonicalize_grouping_key(&mut self) {
        self.signatures.clear();
        self.application_overloads = None;
    }

    pub(crate) fn resolve(
        context: &impl ParseContext,
        name: &OperatorName,
        left: bool,
        right: bool,
    ) -> Self {
        let definition = OperatorLookupService::new(context).visible(name, left, right);
        Self::from_visible(context, name, definition.as_ref())
    }

    pub(crate) fn from_visible(
        context: &impl ParseContext,
        name: &OperatorName,
        definition: Option<&OperatorDefinition>,
    ) -> Self {
        let canonical = if let Some(definition) = definition
            && let Some(declaration_name) = definition.single_declaration_name()
        {
            declaration_name
        } else {
            name
        };
        Self::from_definition(context, canonical, definition)
    }
    /// Complete name binding from an already performed catalog lookup.
    pub(crate) fn from_definition(
        context: &impl ParseContext,
        name: &OperatorName,
        operator: Option<&OperatorDefinition>,
    ) -> Self {
        if let Some(operator) = operator {
            Self {
                name: name.clone(),
                resolution: QueryNameResolution::operator(name),
                application_overloads: if context.parameter_inference_needed() {
                    operator.binary_overloads().map(<[_]>::to_vec)
                } else {
                    None
                },
                // Parameter-free schema expressions need the lookup outcome, not
                // a copy of every overload's inference signature.
                signatures: if context.parameter_inference_needed() {
                    operator.parameter_signatures()
                } else {
                    Vec::new()
                },
            }
        } else {
            Self {
                name: name.clone(),
                resolution: QueryNameResolution::not_found(),
                signatures: Vec::new(),
                application_overloads: None,
            }
        }
    }
    /// Name lookup outcome; overload/type selection is a subsequent operation.
    pub const fn resolution(&self) -> &QueryNameResolution {
        &self.resolution
    }
    pub(crate) fn validate_application_inputs(
        &self,
        arguments: &[SemScalarExpr],
        context: &mut impl ParseContext,
    ) -> Result<Option<(InputTypeConstraint, Option<OperatorIdentity>)>, AnalysisError> {
        if let [left, right] = arguments
            && left.get_type().is_some()
            && right.get_type().is_some()
            && let Some(overloads) = &self.application_overloads
        {
            let resolved = ArithExpr::resolve_overload_binary(
                context,
                &self.name,
                OperatorDefinition::binary(overloads),
                left.clone(),
                right.clone(),
            )?;
            let (value, _) = resolved.into_call_site_expr(context, &self.name)?;
            let types = value
                .get_type()
                .as_ref()
                .map(InputTypeConstraint::exact)
                .unwrap_or_else(|| InputTypeConstraint::types([]));
            return Ok(Some((types, value.operator_declaration().cloned())));
        }
        Ok(None)
    }

    pub(crate) fn infer(
        &self,
        parameters: &mut ParameterResolution<'_>,
        context: &mut impl ParseContext,
        left: Option<&SemScalarExpr>,
        right: Option<&SemScalarExpr>,
    ) -> Result<Option<SemScalarExpr>, AnalysisError> {
        if left.is_some_and(|value| value.constraint_node().is_none())
            && right.is_some_and(|value| value.constraint_node().is_none())
        {
            return Ok(None);
        }
        if context.dialect() == Dialect::sqlite() {
            return Ok(Some(parameters.sqlite_operator(&self.name, left, right)));
        }
        let arguments = Self::arguments(left, right);
        let result = if self.resolution.is_resolved() {
            parameters.call(
                context,
                &self.name.to_string(),
                &arguments,
                &self.signatures,
            )?
        } else {
            parameters.operation(
                &self.name.to_string(),
                &arguments,
                &InputTypeConstraint::any(),
                None,
            )
        };
        Ok(Some(result))
    }
}

#[cfg(test)]
mod test_operator_preserves_implicit_input_range {
    use crate::{
        ast::Dialect, context::ParseContext, sem::PgBuiltInType,
        test_helpers::public_analysis::analyze,
    };

    #[rstest::rstest]
    #[case::operator("select $1 + 1 as n")]
    #[case::cte("with x as (select $1 as n) select n + 1 as total from x")]
    #[case::derived("select n + 1 as total from (select $1 as n) x")]
    #[case::scalar("select (select $1) + 1 as total")]
    #[case::later_use("with x as (select $1 as n) select n, $1 + 1 as total from x")]
    fn operator_preserves_implicit_input_range(#[case] sql: &str) {
        let result = analyze(sql, Dialect::postgres()).unwrap();
        let constraint = result
            .context()
            .parameter_constraints()
            .parameter(1)
            .unwrap()
            .constraint();
        assert!(!constraint.is_any());
        assert!(constraint.allows(&PgBuiltInType::int4()));
        assert!(constraint.allows(&PgBuiltInType::int2()));
        assert!(!constraint.allows(&PgBuiltInType::text()));
        assert_eq!(result.context().reported_problem_count(), 0);
    }
}

impl ResolvedOperator {
    fn arguments(
        left: Option<&SemScalarExpr>,
        right: Option<&SemScalarExpr>,
    ) -> Vec<SemScalarExpr> {
        left.into_iter().chain(right).cloned().collect()
    }
}

/// A table declared by SELECT INTO, not a reference to an existing table.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SelectDestination {
    name: FullName,
    persistence: String,
}
impl SelectDestination {
    pub(crate) fn new(name: &FullName, persistence: &str) -> Self {
        Self {
            name: name.clone(),
            persistence: persistence.to_owned(),
        }
    }
    /// Declared destination name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    /// PostgreSQL persistence marker supplied by the parser.
    pub fn persistence(&self) -> &str {
        &self.persistence
    }
}

crate::sem::definition::definition_struct!(QueryName {
    plain: [name],
    nested: [],
    analysis: [resolution],
});
crate::sem::definition::definition_struct!(QueryOrder {
    plain: [descending, nulls_first],
    nested: [expression, using],
    analysis: [ordering],
});
crate::sem::definition::definition_struct!(QueryFrame {
    plain: [mode, exclusion],
    nested: [start, end],
    analysis: [],
});
crate::sem::definition::definition_struct!(QueryWindow {
    plain: [name, reference_only],
    nested: [reference, partition, order, frame],
    analysis: [],
});
crate::sem::definition::definition_struct!(SelectClauses {
    plain: [group_distinct, into],
    nested: [distinct, group, having, windows],
    analysis: [],
});
crate::sem::definition::definition_struct!(FunctionModifiers {
    plain: [distinct, star, variadic, within_group],
    nested: [within_order, order, filter, over],
    analysis: [],
});
crate::sem::definition::definition_struct!(QueryLock {
    plain: [strength, wait],
    nested: [relations],
    analysis: [],
});
crate::sem::definition::definition_struct!(SemanticQuery {
    plain: [recursive, with_ties, set_all],
    nested: [with, body, order, limit, offset, locks],
    analysis: [],
});
crate::sem::definition::definition_struct!(SemanticValues {
    plain: [],
    nested: [rows],
    analysis: [columns],
});
crate::sem::definition::definition_struct!(QueryCte {
    plain: [name, columns, materialized],
    nested: [statement],
    analysis: [resolution_order],
});
crate::sem::definition::definition_struct!(ResolvedOperator {
    plain: [name],
    nested: [],
    analysis: [resolution, signatures, application_overloads],
});

crate::sem::definition::definition_enum!(QueryGrouping {
    plain: [],
    nested: [Expression, Rollup, Cube, Sets, Simple],
    transparent: [],
    unit: [Empty],
});

crate::sem::definition::definition_enum!(QueryFrameBound {
    plain: [],
    nested: [Preceding, Following],
    transparent: [],
    unit: [UnboundedPreceding, CurrentRow, UnboundedFollowing],
});
