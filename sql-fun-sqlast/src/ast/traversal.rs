//! Mutable traversal of common SQL query syntax, independent of analysis passes.

use crate::{
    ast::{
        Access, Assignment, BooleanExpr, Call, Case, CaseArm, Cast, Collate, Column,
        ColumnConstraint, Conflict, ConstraintExtras, Cte, CteBody, Cycle, Delete, DerivedTable,
        ExclusionElement, Expr, Frame, FrameBound, FromGroup, FromItem, Grouping, InTable,
        IndexExpression, Indirection, Insert, Into, Join, JoinKind, NamedArgument, NullTest,
        OperatorExpr, Order, PartitionBound, PartitionDatum, Query, QueryBody, Raise, Select,
        SetOperation, SetQuery, Slice, StatementNode, Subquery, SyntaxOption, SyntaxValue,
        TableConstraint, TableFunction, TableFunctions, TableSample, Target, TruthTest, TypeName,
        TypedColumn, Update, Window, With, projection::ProjectionScope,
    },
    stack::with_stack as stack_with_stack,
};

pub(in crate::ast) trait AstVisitorMut {
    fn enter_query(&mut self, _query: &mut Query) {}
    fn leave_query(&mut self, _query: &mut Query) {}
    fn enter_with(&mut self, _with: &With) {}
    fn leave_with(&mut self, _with: &With) {}
    fn enter_recursive_restriction(&mut self, _restriction: RecursionRestriction) {}
    fn leave_recursive_restriction(&mut self, _restriction: RecursionRestriction) {}
    fn leave_cte(&mut self, _cte: &mut Cte) {}
    fn expression(&mut self, _expression: &mut Expr) {}
    fn source(&mut self, _source: &mut FromItem) {}
    fn target(&mut self, _target: &mut Target) {}
    fn enter_projection(&mut self, _scope: &mut ProjectionScope<'_>) {}
    fn leave_projection(&mut self, _scope: &mut ProjectionScope<'_>) {}
}
/// Visits each projection collection, including query-bearing expression edges.
pub(in crate::ast) trait WalkSqlMut {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut);
}
impl<T: WalkSqlMut> WalkSqlMut for Vec<T> {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        for item in self {
            item.walk_sql_mut(visitor);
        }
    }
}
impl<T: WalkSqlMut> WalkSqlMut for Option<T> {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        if let Some(item) = self {
            item.walk_sql_mut(visitor);
        }
    }
}
impl<T: WalkSqlMut> WalkSqlMut for Box<T> {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        self.as_mut().walk_sql_mut(visitor);
    }
}
macro_rules! walk_fields {
    ($($type:ty => $($field:ident),+;)+) => {
        $(impl WalkSqlMut for $type {
            fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
                crate::stack::with_stack(|| { $(self.$field.walk_sql_mut(visitor);)+ });
            }
        })+
    };
}
walk_fields! {


    Column => type_name, constraints;
    TableConstraint => extras, constraint, order;
    ConstraintExtras => options, predicate, exclusions;
    ExclusionElement => expression;
    PartitionBound => list, lower, upper;
    Order => expression;
    Cycle => value, default;
    TypeName => modifiers;
    TypedColumn => type_name;
    DerivedTable => query;
    FromGroup => items;
    TableFunctions => calls, columns;
    TableFunction => expression, columns;
    TableSample => relation, arguments, repeatable;
    Window => partition, order, frame;
    Frame => start, end;
    Assignment => indirection, value;
    Conflict => inference, inference_predicate, assignments, predicate, next;
    IndexExpression => expression, options;
    SyntaxOption => value;
    InTable => argument, arguments;
    OperatorExpr => left, right, escape;
    BooleanExpr => arguments;
    NullTest => argument;
    TruthTest => argument;
    Cast => argument, target;
    Collate => argument;
    Call => arguments, within_order, order, filter, over;
    Case => argument, arms, otherwise;
    CaseArm => condition, result;
    Indirection => argument, items;
    Slice => lower, upper;
    NamedArgument => argument;
    Raise => message;
    With => entries;
}

impl WalkSqlMut for Select {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        self.walk_with_order(visitor, &mut []);
    }
}
impl Select {
    fn walk_with_order(&mut self, visitor: &mut impl AstVisitorMut, order: &mut [Order]) {
        visitor.enter_projection(&mut ProjectionScope::new(
            &mut self.targets,
            &mut self.from,
            false,
        ));
        self.into.walk_sql_mut(visitor);
        self.distinct.walk_sql_mut(visitor);
        self.targets.walk_sql_mut(visitor);
        self.from.walk_sql_mut(visitor);
        self.predicate.walk_sql_mut(visitor);
        self.group.walk_sql_mut(visitor);
        self.having.walk_sql_mut(visitor);
        self.windows.walk_sql_mut(visitor);
        order.walk_sql_mut(visitor);
        visitor.leave_projection(&mut ProjectionScope::new(
            &mut self.targets,
            &mut self.from,
            false,
        ));
    }
}
impl WalkSqlMut for Insert {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        visitor.enter_with(&self.with);
        self.with.walk_sql_mut(visitor);
        visitor.enter_projection(&mut ProjectionScope::new(
            &mut self.returning,
            &mut [],
            true,
        ));
        self.columns.walk_sql_mut(visitor);
        self.source.walk_sql_mut(visitor);
        self.conflict.walk_sql_mut(visitor);
        self.returning.walk_sql_mut(visitor);
        visitor.leave_projection(&mut ProjectionScope::new(
            &mut self.returning,
            &mut [],
            true,
        ));
        visitor.leave_with(&self.with);
    }
}
impl WalkSqlMut for Update {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        visitor.enter_with(&self.with);
        self.with.walk_sql_mut(visitor);
        visitor.enter_projection(&mut ProjectionScope::new(
            &mut self.returning,
            &mut self.from,
            true,
        ));
        self.assignments.walk_sql_mut(visitor);
        self.predicate.walk_sql_mut(visitor);
        self.returning.walk_sql_mut(visitor);
        self.from.walk_sql_mut(visitor);
        visitor.leave_projection(&mut ProjectionScope::new(
            &mut self.returning,
            &mut self.from,
            true,
        ));
        visitor.leave_with(&self.with);
    }
}
impl WalkSqlMut for Delete {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        visitor.enter_with(&self.with);
        self.with.walk_sql_mut(visitor);
        visitor.enter_projection(&mut ProjectionScope::new(
            &mut self.returning,
            &mut self.using,
            true,
        ));
        self.predicate.walk_sql_mut(visitor);
        self.returning.walk_sql_mut(visitor);
        self.using.walk_sql_mut(visitor);
        visitor.leave_projection(&mut ProjectionScope::new(
            &mut self.returning,
            &mut self.using,
            true,
        ));
        visitor.leave_with(&self.with);
    }
}
impl WalkSqlMut for StatementNode {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Query(node) => node.walk_sql_mut(visitor),
            Self::Insert(node) => node.walk_sql_mut(visitor),
            Self::Update(node) => node.walk_sql_mut(visitor),
            Self::Delete(node) => node.walk_sql_mut(visitor),
            Self::Merge(node) => node.walk_sql_mut(visitor),
            Self::ForeignTable(node) => node.walk_sql_mut(visitor),
            Self::Vacuum(value) => value.destination.walk_sql_mut(visitor),
            _ => {}
        }
    }
}

#[cfg(test)]
mod foreign_table_traversal_tests {
    use crate::{
        ast::{
            Dialect, Query,
            traversal::{AstVisitorMut, WalkSqlMut},
        },
        parse_statements,
    };

    #[derive(Default)]
    struct QueryCounter(usize);
    impl AstVisitorMut for QueryCounter {
        fn enter_query(&mut self, _query: &mut Query) {
            self.0 += 1;
        }
    }
    #[test]
    fn visits_query_edges_in_foreign_column_and_table_constraints() {
        let mut statement = parse_statements("CREATE FOREIGN TABLE f (LIKE missing, x int DEFAULT (SELECT 1), CHECK ((SELECT true)), y int GENERATED ALWAYS AS ((SELECT 2)) STORED) SERVER absent", Dialect::postgres()).next().unwrap().unwrap();
        let before = statement.deparse_sql(Dialect::postgres()).unwrap();
        let mut counter = QueryCounter::default();
        statement.walk_sql_mut(&mut counter);
        assert_eq!(counter.0, 3);
        assert_eq!(statement.deparse_sql(Dialect::postgres()).unwrap(), before);
    }
}

impl WalkSqlMut for CteBody {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Query(node) => node.walk_sql_mut(visitor),
            Self::Insert(node) => node.walk_sql_mut(visitor),
            Self::Update(node) => node.walk_sql_mut(visitor),
            Self::Delete(node) => node.walk_sql_mut(visitor),
            Self::Merge(node) => node.walk_sql_mut(visitor),
        }
    }
}

impl WalkSqlMut for QueryBody {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Select(node) => node.walk_sql_mut(visitor),
            Self::Values(rows) => rows.walk_sql_mut(visitor),
            Self::Set(node) => node.walk_sql_mut(visitor),
        }
    }
}

impl WalkSqlMut for Expr {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        visitor.expression(self);
        stack_with_stack(|| match self {
            Self::Literal(_)
            | Self::Column(_)
            | Self::Star(_)
            | Self::Parameter(_)
            | Self::SqlValue(_)
            | Self::Default
            | Self::CurrentOf(_)
            | Self::MergeAction => {}
            Self::Operator(node) => node.walk_sql_mut(visitor),
            Self::Boolean(node) => node.walk_sql_mut(visitor),
            Self::NullTest(node) => node.walk_sql_mut(visitor),
            Self::TruthTest(node) => node.walk_sql_mut(visitor),
            Self::Cast(node) => node.walk_sql_mut(visitor),
            Self::Collate(node) => node.walk_sql_mut(visitor),
            Self::Call(node) => node.walk_sql_mut(visitor),
            Self::Case(node) => node.walk_sql_mut(visitor),
            Self::Subquery(node) => node.walk_sql_mut(visitor),
            Self::Array(nodes)
            | Self::Row(nodes)
            | Self::List(nodes)
            | Self::Parenthesized(nodes)
            | Self::Grouping(nodes) => nodes.walk_sql_mut(visitor),
            Self::Indirection(node) => node.walk_sql_mut(visitor),
            Self::NamedArgument(node) => node.walk_sql_mut(visitor),
            Self::Raise(node) => node.walk_sql_mut(visitor),
            Self::InTable(node) => node.walk_sql_mut(visitor),
            Self::Document(node) => node.walk_sql_mut(visitor),
        })
    }
}

impl WalkSqlMut for FromItem {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        visitor.source(self);
        stack_with_stack(|| match self {
            Self::Relation(_) => {}
            Self::Query(node) => {
                walk_restricted(node, visitor, Some(RecursionRestriction::Derived))
            }
            Self::Join(node) => node.walk_sql_mut(visitor),
            Self::Functions(node) => node.walk_sql_mut(visitor),
            Self::Group(node) => node.walk_sql_mut(visitor),
            Self::Sample(node) => node.walk_sql_mut(visitor),
            Self::Xml(node) => node.walk_sql_mut(visitor),
            Self::Json(node) => node.walk_sql_mut(visitor),
        })
    }
}

impl WalkSqlMut for Grouping {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        stack_with_stack(|| match self {
            Self::Expression(node) => node.walk_sql_mut(visitor),
            Self::Empty => {}
            Self::Rollup(nodes) | Self::Cube(nodes) | Self::Sets(nodes) | Self::Simple(nodes) => {
                nodes.walk_sql_mut(visitor)
            }
        })
    }
}

impl WalkSqlMut for Access {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Field(_) | Self::Star => {}
            Self::Index(node) => node.walk_sql_mut(visitor),
            Self::Slice(node) => node.walk_sql_mut(visitor),
        }
    }
}

impl WalkSqlMut for FrameBound {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Preceding(node) | Self::Following(node) => node.walk_sql_mut(visitor),
            Self::UnboundedPreceding | Self::CurrentRow | Self::UnboundedFollowing => {}
        }
    }
}

impl WalkSqlMut for SyntaxValue {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Expression(node) => node.walk_sql_mut(visitor),
            Self::Type(node) => node.walk_sql_mut(visitor),
        }
    }
}

impl WalkSqlMut for Into {
    fn walk_sql_mut(&mut self, _visitor: &mut impl AstVisitorMut) {}
}

impl WalkSqlMut for Target {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        visitor.target(self);
        self.expression.walk_sql_mut(visitor);
    }
}
impl WalkSqlMut for Query {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        stack_with_stack(|| {
            visitor.enter_query(self);
            visitor.enter_with(&self.with);
            self.with.walk_sql_mut(visitor);
            self.body.walk_with_order(visitor, &mut self.order);
            // LIMIT/OFFSET resolve against the outer scope, without this SELECT's FROM.
            self.limit.walk_sql_mut(visitor);
            self.offset.walk_sql_mut(visitor);

            visitor.leave_with(&self.with);
            visitor.leave_query(self);
        });
    }
}
impl QueryBody {
    fn walk_with_order(&mut self, visitor: &mut impl AstVisitorMut, order: &mut [Order]) {
        match self {
            Self::Select(select) => select.walk_with_order(visitor, order),
            _ => self.walk_unscoped_order(visitor, order),
        }
    }
    fn walk_unscoped_order(&mut self, visitor: &mut impl AstVisitorMut, order: &mut [Order]) {
        self.walk_sql_mut(visitor);
        order.walk_sql_mut(visitor);
    }
}
impl<T: WalkSqlMut> WalkSqlMut for [T] {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        for item in self {
            item.walk_sql_mut(visitor);
        }
    }
}

impl WalkSqlMut for ColumnConstraint {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        match self {
            Self::Default(value) | Self::Check(value) | Self::Generated(value, _) => {
                value.walk_sql_mut(visitor)
            }
            _ => {}
        }
    }
}
impl WalkSqlMut for PartitionDatum {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        if let Self::Value(value) = self {
            value.walk_sql_mut(visitor);
        }
    }
}

impl WalkSqlMut for Cte {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        self.body.walk_sql_mut(visitor);
        self.cycle.walk_sql_mut(visitor);
        visitor.leave_cte(self);
    }
}

#[derive(Clone, Copy)]
pub(in crate::ast) enum RecursionRestriction {
    Subquery,
    Derived,
    NullableJoin,
    SetOperand,
}

fn walk_restricted(
    value: &mut impl WalkSqlMut,
    visitor: &mut impl AstVisitorMut,
    restriction: Option<RecursionRestriction>,
) {
    if let Some(restriction) = restriction {
        visitor.enter_recursive_restriction(restriction);
    }
    value.walk_sql_mut(visitor);
    if let Some(restriction) = restriction {
        visitor.leave_recursive_restriction(restriction);
    }
}

impl WalkSqlMut for Subquery {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        walk_restricted(
            &mut self.query,
            visitor,
            Some(RecursionRestriction::Subquery),
        );
        self.test.walk_sql_mut(visitor);
    }
}

impl WalkSqlMut for SetQuery {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        let both = match self.operation {
            SetOperation::Except | SetOperation::Intersect if self.all => {
                Some(RecursionRestriction::SetOperand)
            }
            _ => None,
        };
        let right = if matches!(self.operation, SetOperation::Except) {
            Some(RecursionRestriction::SetOperand)
        } else {
            both
        };
        walk_restricted(&mut self.left, visitor, both);
        walk_restricted(&mut self.right, visitor, right);
    }
}

impl WalkSqlMut for Join {
    fn walk_sql_mut(&mut self, visitor: &mut impl AstVisitorMut) {
        let left = match self.kind {
            JoinKind::Right | JoinKind::Full => Some(RecursionRestriction::NullableJoin),
            _ => None,
        };
        let right = match self.kind {
            JoinKind::Left | JoinKind::Full => Some(RecursionRestriction::NullableJoin),
            _ => None,
        };
        walk_restricted(&mut self.left, visitor, left);
        walk_restricted(&mut self.right, visitor, right);
        self.condition.walk_sql_mut(visitor);
    }
}
