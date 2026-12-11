use crate::sem::operators::BinaryCastCandidate;
mod arith_expr;
mod array;
mod array_subquery;
mod ast;
mod boolean;
mod case_expr;
mod cast_expr;
mod coalesce;
mod collate;
mod column_ref;
mod const_expr;
mod constrained;
mod context;
mod distinct;
mod document;
mod exists;
mod func_call;
pub(crate) mod grouping;
mod indirect;
mod membership;
mod min_max;
mod named_arg;
mod param_ref;
mod raise;
mod resolved;
mod source_column;
mod sql_value;
mod sub_link;
mod truth_test;
mod whole_row;

pub use self::{
    arith_expr::{ArithExpr, SqliteLikeExpr},
    array::ArrayExpr,
    array_subquery::ArraySubqueryExpr,
    boolean::{BooleanExpr, NullTestExpr},
    case_expr::{CaseExpr, CaseWhen},
    cast_expr::{ImplicitCastExpr, TypeCastExpr},
    coalesce::CoalesceExpr,
    collate::CollateExpr,
    column_ref::{
        ColumnReferenceExpr, CteColumnRef, MergeRecordColumnRef, OutputColumnRef,
        QualifiedColumnFailure, SubQueryColumnRef, SystemColumnRef, TableColumnRef,
    },
    const_expr::ScalarConstExpr,
    constrained::ConstrainedExpr,
    context::ScalarAnalysisContext,
    distinct::DistinctExpr,
    document::DocumentScalarExpr,
    exists::ExistsExpr,
    func_call::{FuncCallArgs, FuncCallExpr, FunctionBinding},
    grouping::{GroupingArgument, GroupingExpr},
    indirect::{ArraySubscript, ArraySubscripts, IndirectionExpr},
    membership::{MembershipComparison, MembershipExpr},
    min_max::MinMaxExpr,
    named_arg::NamedArgExpr,
    param_ref::ParamRef,
    raise::RaiseExpr,
    source_column::SourceColumnExpr,
    sql_value::SqlValueExpr,
    sub_link::SubLinkExpr,
    truth_test::TruthTestExpr,
    whole_row::WholeRowExpr,
};
pub(crate) use self::{
    case_expr::SqliteCaseBuilder,
    document::{DocumentFormat, DocumentOption},
    whole_row::WholeRowFields,
};
use crate::sem::definition::DefinitionRef;
use crate::{
    StringSpan,
    ast::{Dialect, Expr as AstExpr, Name, TypeName, ddl::AlterDefinition as AstAlterDefinition},
    context::{BaseParseContext, ParseContext as ContextParseContext},
    names::{
        AliasName as NamesAliasName, ColumnName, FullName as NamesFullName,
        TableName as NamesTableName,
    },
    sem::{
        AnalysisError, AnalysisProblem, BinaryOperatorDefinition,
        ColumnCollection as SemColumnCollection, ColumnRename, CommonType, DeleteRowColumn,
        DeleteRowVersion, FromClause, FunctionModifiers, InputTypeConstraint, MergeRecordRole,
        OperatorIdentity, OverloadVariant, ParameterConstraints, ParseContext, PgBuiltInType,
        QueryNameResolution, QueryProblem, ResolutionFailure, ResolvedCast, ResolvedOperator,
        TypeDefinition as SemTypeDefinition, TypeReference, ViewId, WildcardQualifiers,
        WildcardRewriteError, WithClause,
        cast_resolution::CastResolution,
        create_table::ColumnDefinition,
        parameter_resolution::ParameterResolution,
        problem::TruthTestProblem,
        traversal::{ColumnReferenceKind, SemanticVisitor, SemanticVisitorMut},
        with_stack,
    },
};

trait SemScalarExprNode {
    fn get_type(&self) -> Option<TypeReference>;
    fn is_not_null(&self) -> Option<bool>;
}

/// Internal argument container; it has no scalar type, nullability or output name.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ListExpr(Vec<SemScalarExpr>);

/// An anonymous SQL row with ordered, analyzed fields.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RowExpr(Vec<SemScalarExpr>);

impl RowExpr {
    pub(crate) fn new(fields: &[SemScalarExpr]) -> Self {
        Self(fields.to_vec())
    }

    /// Fields in SQL constructor order.
    pub fn fields(&self) -> &[SemScalarExpr] {
        &self.0
    }

    pub(super) fn field(&self, name: &str) -> Option<&SemScalarExpr> {
        let index = name
            .strip_prefix('f')?
            .parse::<usize>()
            .ok()?
            .checked_sub(1)?;
        if name != format!("f{}", index + 1) {
            return None;
        }
        self.0.get(index)
    }

    fn coerced_for_cast(
        &self,
        context: &impl ParseContext,
        target: &TypeReference,
    ) -> Option<Self> {
        let targets = target.row_columns(context)?.field_types()?;
        if self.0.len() != targets.len() {
            return None;
        }
        let fields: Option<Vec<_>> = self
            .0
            .iter()
            .zip(targets)
            .map(|(value, target)| value.coerced_row_field(context, &target))
            .collect();
        Some(Self::new(&fields?))
    }
}

#[cfg(test)]
mod row_cast_tests {
    use crate::{
        sem::{
            CastContext, CastDefinition, ColumnCollection, ColumnDefinition, PgBuiltInType,
            TypeDefinition, TypeReference,
            scalar_expr::{ScalarConstExpr, SemScalarExpr},
        },
        test_helpers::TestParseContext,
    };

    #[test]
    fn field_casts_retain_target_types_and_nullability() {
        let mut context = TestParseContext::default();
        context.set_get_implicit_cast_result(
            &PgBuiltInType::int4(),
            &PgBuiltInType::int8(),
            Some(CastDefinition::new(CastContext::explicit())),
        );
        let target = TypeReference::dynamic(&TypeDefinition::implicit_composite(
            &ColumnCollection::new(vec![
                ColumnDefinition::new(&None, Some(&PgBuiltInType::int8()), None, &[]),
                ColumnDefinition::new(&None, Some(&PgBuiltInType::int4()), None, &[]),
            ]),
        ));
        let mut value = SemScalarExpr::row(&[
            SemScalarExpr::literal(&ScalarConstExpr::new_integer(1)),
            ScalarConstExpr::null(),
        ]);
        assert!(value.coerce_row_cast(&context, &target));
        let fields = value.as_row().unwrap().fields();
        assert_eq!(fields[0].get_type(), Some(PgBuiltInType::int8()));
        assert_eq!(fields[0].is_not_null(), Some(true));
        assert_eq!(fields[1].get_type(), Some(PgBuiltInType::int4()));
        assert_eq!(fields[1].is_not_null(), Some(false));
    }

    #[test]
    fn rejected_row_cast_preserves_original_fields() {
        let context = TestParseContext::default();
        let mut value =
            SemScalarExpr::row(&[SemScalarExpr::literal(&ScalarConstExpr::new_integer(1))]);
        let original = value.clone();
        let target = TypeReference::dynamic(&TypeDefinition::implicit_composite(
            &ColumnCollection::new(vec![ColumnDefinition::new(
                &None,
                Some(&PgBuiltInType::bool()),
                None,
                &[],
            )]),
        ));
        assert!(!value.coerce_row_cast(&context, &target));
        assert_eq!(value, original);
    }
}

impl RowExpr {
    fn get_type(&self) -> TypeReference {
        let columns = self
            .0
            .iter()
            .enumerate()
            .map(|(index, value)| {
                ColumnDefinition::new(
                    &Some(ColumnName::from(format!("f{}", index + 1).as_str())),
                    value.get_type().as_ref(),
                    value.is_not_null(),
                    &[],
                )
            })
            .collect();
        TypeReference::dynamic(&SemTypeDefinition::ImplicitComposite(
            SemColumnCollection::new(columns),
        ))
    }
}

#[cfg(test)]
mod test_row_fields_preserve_order_types_nullability_and_nested_shape {
    use crate::{
        ast::Dialect,
        names::ColumnName,
        sem::{PgBuiltInType, SemScalarExpr},
        test_helpers::query::resolve,
    };

    #[test]
    fn row_fields_preserve_order_types_nullability_and_nested_shape() {
        let (query, context) = resolve(
            "SELECT ROW(1, NULL, ROW(true, 2::bigint)) AS value",
            Dialect::postgres(),
            true,
        )
        .unwrap();
        assert_eq!(context.reported_problem_count(), 0);
        let value = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        let row = value.as_row().unwrap();
        assert_eq!(row.fields().len(), 3);
        assert_eq!(row.fields()[0].get_type(), Some(PgBuiltInType::int4()));
        assert_eq!(row.fields()[1].is_not_null(), Some(false));
        let nested = row.fields()[2].as_row().unwrap();
        assert_eq!(nested.fields()[0].get_type(), Some(PgBuiltInType::bool()));
        assert_eq!(nested.fields()[1].get_type(), Some(PgBuiltInType::int8()));
        assert!(value.get_type().unwrap().is_dynamic());
        let columns = value.composite_columns(&context).unwrap();
        assert_eq!(
            columns.column_at(0).unwrap().name(),
            &Some(ColumnName::from("f1"))
        );
        assert_eq!(columns.column_at(1).unwrap().is_not_null(), Some(false));
        let encoded = serde_json::to_string(value).unwrap();
        let decoded: SemScalarExpr = serde_json::from_str(&encoded).unwrap();
        assert_eq!(value, &decoded);
    }
}

impl RowExpr {
    fn walk<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        for field in &mut self.0 {
            field.walk(visitor)?;
        }
        Ok(())
    }
    fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for field in &self.0 {
            field.visit(visitor)?;
        }
        Ok(())
    }
}

impl ListExpr {
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub fn get(&self, index: usize) -> Option<&SemScalarExpr> {
        self.0.get(index)
    }
}

#[cfg(test)]
mod list_contract_tests {
    use crate::sem::scalar_expr::{ScalarConstExpr, SemScalarExpr};

    #[test]
    fn internal_lists_have_no_scalar_metadata_and_retain_their_arguments() {
        let element = SemScalarExpr::literal(&ScalarConstExpr::new_integer(1));
        let list = SemScalarExpr::list(std::slice::from_ref(&element));
        assert!(!list.is_membership_row());
        assert_eq!(list.get_type(), None);
        assert_eq!(list.is_not_null(), None);
        assert_eq!(list.get_column_def(), None);
        assert_eq!(list.get_column_name(), "");
        assert_eq!(list.into_list_values().unwrap(), vec![element]);
    }
}

impl ListExpr {
    pub fn into_inner(self) -> Vec<SemScalarExpr> {
        self.0
    }
}

/// scalar explation in semantic ast
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SemScalarExpr {
    /// Bound expression-backed FROM column, retaining its value and null extension.
    SourceColumn(Box<SourceColumnExpr>),
    /// A qualified whole-row value with its completed source lookup.
    WholeRow(Box<WholeRowExpr>),
    /// Anonymous SQL row constructor.
    Row(RowExpr),
    /// array expression
    Array(ArrayExpr),
    /// ARRAY(query) retaining its analyzed child and result type domain.
    ArraySubquery(ArraySubqueryExpr),
    /// SQL/JSON or SQL/XML expression with resolved operands.
    Document(Box<DocumentScalarExpr>),
    /// const expression
    Const(ScalarConstExpr),
    /// column reference expression
    ColumnRef(ColumnReferenceExpr),
    /// function call expression
    FuncCall(FuncCallExpr),
    /// PostgreSQL grouping bit mask with resolved grouping-key bindings.
    Grouping(GroupingExpr),
    /// arith expression
    Arith(ArithExpr),
    /// type casting expression
    TypeCast(TypeCastExpr),
    /// cast expression
    Case(CaseExpr),
    /// boolean expression
    Boolean(BooleanExpr),
    /// null test expression
    NullTest(NullTestExpr),
    /// SQL truth predicate retaining its operand and tested truth value.
    TruthTest(TruthTestExpr),
    /// Null-safe distinctness, retaining its analyzed comparison.
    Distinct(DistinctExpr),
    /// IN/NOT IN with analyzed operands and comparison bindings.
    Membership(Box<MembershipExpr>),
    /// sub-query expression
    SubLink(SubLinkExpr),
    /// EXISTS predicate retaining its analyzed query.
    Exists(ExistsExpr),
    /// calesce expression
    Coalesce(CoalesceExpr),
    /// min-max expressions
    MinMax(MinMaxExpr),
    /// collate explressions
    Collate(CollateExpr),
    /// SQL standard value expression
    SqlValue(SqlValueExpr),
    /// parameter reference expression
    Param(ParamRef),

    /// SQL constraint expression retaining parameter-dependent type alternatives.
    Constrained(ConstrainedExpr),
    /// named argument expression
    NamedArg(NamedArgExpr),
    /// indirectrion expression
    Indirection(IndirectionExpr),
    /// implicit cast expression
    ///
    /// # Note
    ///
    /// `ImplicitCast` is not in Syntax level AST.
    ///
    /// `sql-fun` inserts implicit cast at a implicit conversion as needed.
    ///
    ImplicitCast(ImplicitCastExpr),

    /// expression list
    List(ListExpr),

    /// The action performed by the enclosing PostgreSQL MERGE.
    MergeAction,

    /// Unexpected syntax node in expression
    Unexpected(String),

    /// SQLite trigger control flow with an analyzed error message where applicable.
    Raise(RaiseExpr),
}

impl SemScalarExpr {
    fn resolve_predicate(
        self,
        context: &mut impl ParseContext,
        clause: &str,
    ) -> Result<Self, AnalysisError> {
        // SQLite applies numeric truthiness at execution and retains the operand's type.
        if context.dialect() != Dialect::postgres() {
            return Ok(self);
        }
        if self.constraint_node().is_some() {
            return Ok(self);
        }
        let Some(operand_type) = self.common_type_input() else {
            // Deferred inputs are constrained by parameter inference. An unresolved
            // name or operation already carries its own diagnostic.
            return Ok(self);
        };
        let boolean = PgBuiltInType::bool();
        if operand_type == boolean {
            return Ok(self);
        }
        if operand_type == CommonType::unknown() {
            if let Some(text) = self.predicate_string_literal()
                && !TruthTestExpr::valid_boolean_input(text)
            {
                context.report_analysis_problem(AnalysisProblem::truth_test(
                    TruthTestProblem::invalid_literal(text),
                ))?;
                return Ok(self);
            }
            return Self::wrap_resolved_implicit_cast(context, &boolean, &self);
        }

        // Parameter inference enumerates sources using the same catalog lookup.
        let Some(conversion) = context.get_implicit_cast(&operand_type, &boolean) else {
            context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::predicate_type(clause, &operand_type),
            ))?;
            return Ok(self);
        };
        Self::implicit_cast_with_conversion(context, &boolean, &self, Some(&conversion))
    }

    /// Return the predicate operand before its outer implicit coercion.
    pub(crate) fn predicate_operand(&self) -> &Self {
        match self {
            Self::ImplicitCast(cast) => cast.projection_operand().0,
            _ => self,
        }
    }

    fn predicate_string_literal(&self) -> Option<&str> {
        if let Some(collate) = self.as_collate() {
            return collate.argument().predicate_string_literal();
        }
        self.as_const()?.as_string()
    }
}

impl SemScalarExpr {
    /// Type used by common-type selection, preserving SQL unknown literals.
    pub(crate) fn common_type_input(&self) -> Option<TypeReference> {
        if let Some(named) = self.as_named_argument() {
            return named.value().common_type_input();
        }
        if let Some(collate) = self.as_collate() {
            return collate.argument().common_type_input();
        }
        if self
            .as_const()
            .is_some_and(|constant| constant.is_null() || constant.as_string().is_some())
        {
            return Some(CommonType::unknown());
        }
        self.get_type()
    }

    /// Available SQL identity without deparsing or resolving the expression again.
    pub(crate) fn diagnostic_identity(&self) -> Option<String> {
        match self {
            Self::FuncCall(value) => Some(value.name().to_string()),
            Self::ColumnRef(value) => Some(value.get_column_name().to_string()),
            Self::SourceColumn(value) => Some(value.name().to_string()),
            Self::Param(value) => Some(format!("${}", value.position())),
            _ => None,
        }
    }

    /// SQL construct description for diagnostics; does not deparse or reanalyze the expression.
    pub(crate) const fn diagnostic_kind(&self) -> &'static str {
        match self {
            Self::SourceColumn(_) | Self::ColumnRef(_) => "column reference",
            Self::WholeRow(_) => "whole-row reference",
            Self::Row(_) => "row constructor",
            Self::Array(_) => "array constructor",
            Self::ArraySubquery(_) => "array subquery",
            Self::Const(_) => "literal",
            Self::FuncCall(_) => "function call",
            Self::Grouping(_) => "GROUPING expression",
            Self::Arith(_) => "operator expression",
            Self::TypeCast(_) => "cast expression",
            Self::Case(_) => "CASE expression",
            Self::Boolean(_) => "boolean expression",
            Self::NullTest(_) => "NULL test",
            Self::TruthTest(_) => "truth test",
            Self::Distinct(_) => "distinctness predicate",
            Self::Membership(_) => "IN predicate",
            Self::SubLink(_) => "subquery expression",
            Self::Exists(_) => "EXISTS predicate",
            Self::Coalesce(_) => "COALESCE expression",
            Self::MinMax(_) => "GREATEST/LEAST expression",
            Self::Collate(_) => "COLLATE expression",
            Self::Document(_) => "document expression",
            Self::SqlValue(_) => "SQL value expression",
            Self::Param(_) => "parameter",
            Self::Constrained(_) => "type-constrained expression",
            Self::NamedArg(_) => "named argument",
            Self::Indirection(_) => "member or array access",
            Self::ImplicitCast(_) => "implicitly cast expression",
            Self::List(_) => "expression list",
            Self::MergeAction => "MERGE action",
            Self::Raise(_) => "RAISE expression",
            Self::Unexpected(_) => "unrecognized expression",
        }
    }
    pub(crate) fn matches_column(&self, rename: &ColumnRename) -> bool {
        if let Self::ColumnRef(value) = self {
            value.matches_column(rename)
        } else {
            false
        }
    }

    pub(crate) const fn namespace_reference(&self) -> Option<(&str, &ColumnName, bool)> {
        if let Self::ColumnRef(value) = self {
            value.namespace_reference()
        } else {
            None
        }
    }

    pub(crate) const fn mark_unqualified_column(mut self) -> Self {
        if let Self::ColumnRef(value) = &mut self {
            value.mark_unqualified();
        }
        self
    }
    pub(crate) fn renamed_column_output(&self, rename: &ColumnRename) -> Option<&ColumnName> {
        if let Self::ColumnRef(value) = self {
            value.renamed_output(rename)
        } else {
            None
        }
    }

    pub(crate) fn set_projection_name(&mut self, name: &ColumnName) {
        if let Self::ColumnRef(value) = self {
            value.set_projection_name(name);
        }
    }
    pub(crate) fn rename_bound_column(&mut self, rename: &ColumnRename) {
        match self {
            Self::ColumnRef(value) => value.rename_column(rename),
            Self::WholeRow(value) => value.rename_column(rename),
            Self::Indirection(value) => value.rename_column(rename),
            _ => {}
        }
    }

    pub(crate) fn rename_bound_relation(&mut self, old: &NamesTableName, new: &NamesTableName) {
        match self {
            Self::ColumnRef(value) => value.rename_relation(old, new),
            Self::WholeRow(value) => value.rename_relation(old, new),
            Self::FuncCall(value) => value.rename_relation(old, new),
            Self::TypeCast(value) => value.rename_relation(old, new),
            Self::ImplicitCast(value) => value.rename_relation(old, new),
            Self::Membership(value) => value.rename_relation(old, new),
            _ => {}
        }
    }

    pub(crate) fn permits_schema_default(&self, context: &impl BaseParseContext) -> bool {
        self.check_references_resolved()
            && self.preserves_view_rows(context)
            && !matches!(self, Self::Param(_))
    }

    pub(crate) fn check_references_resolved(&self) -> bool {
        self.grouping_references_resolved()
            && match self {
                Self::ColumnRef(_) => self.get_column_def().is_some(),
                Self::WholeRow(value) => value.failure_code().is_none(),
                _ => self.get_type().is_some() || self.as_const().is_some(),
            }
    }

    pub(super) fn grouping_references_resolved(&self) -> bool {
        match self {
            Self::ColumnRef(value) => value.grouping_reference_resolved(),
            Self::Grouping(value) => value.is_valid(),
            Self::FuncCall(value) => value.name_resolution().is_resolved(),
            Self::TypeCast(value) => value.resolution().is_resolved() && !value.invalid_oid_alias(),
            Self::ImplicitCast(value) => !value.invalid_oid_alias(),
            Self::Arith(value) => value
                .binding()
                .is_none_or(|binding| binding.resolution().is_resolved()),
            Self::Unexpected(_) => false,
            _ => true,
        }
    }
    pub(super) fn normalize_grouping_cast(&mut self) {
        if let Self::TypeCast(value) = self
            && let Some(operand) = value.grouping_key_operand()
        {
            *self = operand.clone();
        }
    }
    pub(super) fn canonicalize_grouping_key(&mut self) {
        match self {
            Self::Grouping(value) => value.canonicalize_grouping_key(),
            Self::MinMax(value) => value.canonicalize_grouping_key(),
            Self::Array(value) => value.canonicalize_grouping_key(),
            Self::ArraySubquery(value) => value.canonicalize_grouping_key(),
            Self::Case(value) => value.canonicalize_grouping_key(),
            Self::TruthTest(value) => value.canonicalize_grouping_key(),
            Self::Distinct(value) => value.canonicalize_grouping_key(),
            Self::Membership(value) => value.canonicalize_grouping_key(),
            Self::Coalesce(value) => value.canonicalize_grouping_key(),
            Self::FuncCall(value) => value.canonicalize_grouping_key(),
            Self::Arith(value) => value.canonicalize_grouping_key(),
            Self::Param(value) => value.canonicalize_grouping_key(),
            Self::NamedArg(value) => value.canonicalize_grouping_key(),
            Self::Collate(value) => value.canonicalize_grouping_key(),
            Self::Document(value) => value.canonicalize_grouping_key(),
            Self::Constrained(value) => value.canonicalize_grouping_key(),
            Self::ColumnRef(value) => value.canonicalize_grouping_key(),
            _ => {}
        }
    }
    /// Completed qualification failure for a direct column reference.
    pub const fn qualification_failure(&self) -> Option<&QualifiedColumnFailure> {
        if let Self::ColumnRef(reference) = self {
            reference.qualification_failure()
        } else {
            None
        }
    }
    /// Resolved table-column binding, when this expression directly references one.
    pub const fn table_column_reference(&self) -> Option<&TableColumnRef> {
        if let Self::ColumnRef(reference) = self {
            reference.table_column_reference()
        } else {
            None
        }
    }
    /// Resolved PostgreSQL system attribute, when directly referenced.
    pub const fn system_column_reference(&self) -> Option<&SystemColumnRef> {
        if let Self::ColumnRef(reference) = self {
            reference.system_column_reference()
        } else {
            None
        }
    }
    pub(crate) const fn function_dependency(&self) -> Option<&NamesFullName> {
        if let Self::FuncCall(call) = self {
            call.name_resolution().function_identity()
        } else {
            None
        }
    }

    /// MERGE record binding, when this is a direct column reference.
    pub const fn merge_record_reference(&self) -> Option<&MergeRecordColumnRef> {
        match self {
            Self::ColumnRef(reference) => reference.merge_record_reference(),
            _ => None,
        }
    }

    pub(crate) fn coerce_row_cast(
        &mut self,
        context: &impl ParseContext,
        target: &TypeReference,
    ) -> bool {
        let Self::Row(row) = self else {
            return false;
        };
        let record = TypeReference::from_master_type_name("record");
        if *target == record {
            return true;
        }
        let Some(coerced) = row.coerced_for_cast(context, target) else {
            // Generic record I/O casts (for example to text) use the existing cast service.
            return context.get_explicit_cast(&record, target).is_some();
        };
        *row = coerced;
        true
    }

    fn coerced_row_field(
        &self,
        context: &impl ParseContext,
        target: &TypeReference,
    ) -> Option<Self> {
        let mut value = self.clone();
        let row_cast = value.coerce_row_cast(context, target);
        let mut conversion = None;
        if let Some(source) = value.get_type() {
            if source == *target {
                return Some(value);
            }
            let convertible = if source.is_dynamic() {
                source.implicit_match_context(target, context).is_some()
            } else {
                conversion = context.get_explicit_cast(&source, target);
                conversion.is_some()
            };
            if !row_cast && !convertible {
                return None;
            }
        }
        Some(Self::explicit_cast_with_conversion_routine(
            &value,
            target,
            conversion.as_ref(),
        ))
    }

    const fn is_row_constructor(&self) -> bool {
        matches!(self, Self::Row(_))
    }

    pub(crate) const fn merge_action() -> Self {
        Self::MergeAction
    }
    /// PostgreSQL DELETE RETURNING row-image binding, when this is a direct column.
    pub const fn delete_row_reference(&self) -> Option<&DeleteRowColumn> {
        match self {
            Self::ColumnRef(reference) => reference.delete_row_reference(),
            _ => None,
        }
    }
    pub(crate) fn merge_record_column(self, role: MergeRecordRole, nullable: bool) -> Self {
        match self {
            Self::ColumnRef(reference) => Self::column_reference(
                ColumnReferenceExpr::merge_record(role, &reference, nullable),
            ),
            _ => unreachable!("MERGE record lookup must produce a column reference"),
        }
    }
    pub(crate) fn delete_row_column(self, version: DeleteRowVersion) -> Self {
        match self {
            Self::ColumnRef(reference) => {
                Self::column_reference(ColumnReferenceExpr::delete_row(version, &reference))
            }
            _ => unreachable!("row-image lookup must produce a column reference"),
        }
    }
    pub(crate) fn bound_view_column(&self, id: ViewId) -> Option<&ColumnName> {
        if let Self::ColumnRef(column) = self {
            column.bound_view_column(id)
        } else {
            None
        }
    }

    pub(crate) fn is_window_or_set_returning_call(&self, context: &impl BaseParseContext) -> bool {
        if let Self::FuncCall(call) = self {
            call.modifiers().over().is_some() || call.returns_set(context) == Some(true)
        } else if let Self::Constrained(value) = self {
            value
                .function_binding()
                .is_some_and(|binding| binding.modifiers().over().is_some())
        } else {
            false
        }
    }

    pub(crate) fn preserves_view_rows(&self, context: &impl BaseParseContext) -> bool {
        if let Self::FuncCall(call) = self {
            if call.signature_is_deferred() || call.modifiers().over().is_some() {
                return false;
            }
            if let Some(overload) = call.overload()
                && let Some(name) = call.name_resolution().function_identity()
            {
                return context.function_preserves_view_rows(name, overload);
            }
        }
        true
    }

    pub(crate) fn view_source_column(&self) -> Option<&ColumnName> {
        if let Self::ColumnRef(value) = self {
            value.view_source_column()
        } else {
            None
        }
    }

    pub(crate) fn with_source_reference_name(
        self,
        alias: &NamesAliasName,
        column: &ColumnName,
    ) -> Self {
        match self {
            Self::SourceColumn(value) => {
                Self::SourceColumn(Box::new(value.with_reference_name(alias, column)))
            }
            Self::ColumnRef(reference) => {
                Self::column_reference(reference.with_reference_name(alias, column))
            }
            _ => self,
        }
    }

    pub(crate) const fn column_reference(reference: ColumnReferenceExpr) -> Self {
        Self::ColumnRef(reference)
    }
    fn retain_cast_binding(&mut self, cast: &TypeCastExpr) {
        if let Self::Constrained(value) = self {
            value.retain_cast_binding(cast);
        }
    }
    fn retain_operator_binding(&mut self, binding: &ResolvedOperator) {
        if let Self::Constrained(value) = self {
            value.retain_operator_binding(binding);
        }
    }
    pub(crate) fn retain_semantic_call(&mut self, call: &FuncCallExpr) {
        if let Self::Constrained(value) = self {
            value.retain_semantic_call(call);
        }
    }
    /// The selected ordinary binary operator call, when overload resolution succeeded.
    pub fn as_binary_operator(&self) -> Option<&arith_expr::BinaryOpCallSite> {
        if let Self::Arith(ArithExpr::OpBinary(call)) = self {
            Some(call)
        } else {
            None
        }
    }

    /// Operands of an analyzed binary operator expression, including failed calls.
    pub fn binary_operator_operands(&self) -> Option<(&Self, &Self)> {
        match self {
            Self::Arith(ArithExpr::OpBinary(call)) => Some((call.argument(0)?, call.argument(1)?)),
            Self::Arith(ArithExpr::UndefinedOperator(call)) => {
                Some((call.argument(0)?, call.argument(1)?))
            }
            Self::Arith(ArithExpr::OpAnyBinary(call)) => Some(call.operands()),
            Self::Arith(ArithExpr::OpAllBinary(call)) => Some(call.operands()),
            Self::Arith(ArithExpr::UndefinedOperatorAny(call)) => Some(call.operands()),
            Self::Arith(ArithExpr::UndefinedOperatorAll(call)) => Some(call.operands()),
            _ => None,
        }
    }

    /// Completed operator-name binding retained before and after parameter inference.
    pub fn operator_binding(&self) -> Option<&ResolvedOperator> {
        match self {
            Self::Arith(value) => value.binding(),
            Self::Constrained(value) => value.operator_binding(),
            _ => None,
        }
    }
    /// Original PostgreSQL operator declaration when analysis selected an overload.
    #[must_use]
    pub fn operator_declaration(&self) -> Option<&OperatorIdentity> {
        match self {
            Self::Arith(ArithExpr::OpBinary(value)) => value.declaration(),
            Self::Arith(ArithExpr::OpRightUnary(value)) => value.declaration(),
            Self::Arith(ArithExpr::OpAnyBinary(value)) => value.declaration(),
            Self::Arith(ArithExpr::OpAllBinary(value)) => value.declaration(),
            Self::Constrained(value) => value.operator_declaration(),
            _ => None,
        }
    }

    pub(crate) fn set_operator_binding(&mut self, binding: ResolvedOperator) {
        if let Self::Arith(call) = self {
            call.set_binding(binding);
        }
    }
    pub(crate) fn set_function_candidates(&mut self, candidates: Option<Vec<OverloadVariant>>) {
        if let Self::FuncCall(call) = self {
            call.set_candidates(candidates);
        }
    }
    pub(crate) fn set_function_name_resolution(&mut self, outcome: QueryNameResolution) {
        if let Self::FuncCall(call) = self {
            call.set_name_resolution(outcome);
        }
    }
    pub(crate) fn set_function_modifiers(&mut self, modifiers: FunctionModifiers) {
        if let Self::FuncCall(call) = self {
            call.set_modifiers(modifiers);
        }
    }
    pub(crate) const fn output_index(&self) -> Option<usize> {
        match self {
            Self::ColumnRef(value) => value.output_index(),
            _ => None,
        }
    }
    pub(crate) fn constraint_binding(&self) -> Option<(&str, &ColumnName)> {
        match self {
            Self::ColumnRef(value) => value.constraint_binding(),
            _ => None,
        }
    }

    pub(crate) const fn constraint_node(&self) -> Option<usize> {
        match self {
            Self::SourceColumn(value) => value.value().constraint_node(),
            Self::NamedArg(value) => value.value().constraint_node(),
            Self::Param(value) => value.node(),
            Self::Constrained(value) => value.node(),
            Self::MinMax(value) => value.node(),
            Self::Array(value) => value.node(),
            Self::ArraySubquery(value) => value.node(),
            Self::Case(value) => value.node(),
            Self::TruthTest(value) => value.node(),
            Self::Distinct(value) => value.node(),
            Self::Membership(value) => value.node(),
            Self::Coalesce(value) => value.node(),
            Self::Collate(value) => value.argument().constraint_node(),
            _ => None,
        }
    }
    pub(crate) fn parameter(position: u32, node: usize, constraint: &InputTypeConstraint) -> Self {
        Self::Param(ParamRef::new(position, node, constraint))
    }
    /// Retained explicit collation reference and its analyzed operand.
    pub const fn as_collate(&self) -> Option<&CollateExpr> {
        if let Self::Collate(value) = self {
            Some(value)
        } else {
            None
        }
    }

    pub(crate) const fn collate(value: CollateExpr) -> Self {
        Self::Collate(value)
    }

    pub(crate) fn validate_collation(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let Self::Collate(value) = self {
            value.validate_type(context)?;
        }
        Ok(())
    }

    /// Structured COALESCE with analyzed operands and inferred coercions.
    pub const fn as_coalesce(&self) -> Option<&CoalesceExpr> {
        if let Self::Coalesce(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// Structured CASE with analyzed conditions, results, and implicit coercions.
    pub const fn as_case(&self) -> Option<&CaseExpr> {
        match self {
            Self::Case(value) => Some(value),
            _ => None,
        }
    }
    /// Analyzed ARRAY constructor, including its elements and type outcome.
    pub const fn as_array(&self) -> Option<&ArrayExpr> {
        if let Self::Array(value) = self {
            Some(value)
        } else {
            None
        }
    }
    /// PostgreSQL GREATEST/LEAST semantics, when this is a MinMax expression.
    pub const fn as_min_max(&self) -> Option<&MinMaxExpr> {
        if let Self::MinMax(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(crate) fn min_max(value: &MinMaxExpr) -> Self {
        Self::MinMax(value.clone())
    }
    pub(crate) fn retain_indirection(&mut self, indirection: &IndirectionExpr) {
        if let Self::Constrained(value) = self {
            value.retain_indirection(indirection);
        }
    }
    pub(crate) fn constrained(value: &ConstrainedExpr) -> Self {
        Self::Constrained(value.clone())
    }

    /// get Const variant
    pub const fn as_const(&self) -> Option<&ScalarConstExpr> {
        match self {
            Self::Const(c) => Some(c),
            _ => None,
        }
    }

    /// get SqlValue variant
    pub const fn as_sql_value(&self) -> Option<&SqlValueExpr> {
        match self {
            Self::SqlValue(v) => Some(v),
            _ => None,
        }
    }

    /// create new const expr
    #[cfg(test)]
    pub const fn new_const(value: ScalarConstExpr) -> Self {
        Self::Const(value)
    }

    fn builtin_boolean_type() -> Option<TypeReference> {
        Some(TypeReference::concrete_type_ref(
            PgBuiltInType::bool()
                .full_name()
                .expect("nominal type identity"),
            false,
        ))
    }

    /// determine expression value type
    #[must_use]
    pub fn get_type(&self) -> Option<TypeReference> {
        match self {
            Self::SourceColumn(value) => value.value().get_type(),
            Self::Const(scalar_const_expr) => scalar_const_expr.get_type(),
            Self::FuncCall(func_call_expr) => func_call_expr.get_type(),
            Self::Arith(arith_expr) => arith_expr.get_type(),
            Self::TypeCast(type_cast_expr) => type_cast_expr.get_type(),
            Self::Case(case_expr) => case_expr.get_type(),
            Self::Boolean(_boolean_expr) => Self::builtin_boolean_type(),
            Self::NullTest(_null_test_expr) => Self::builtin_boolean_type(),
            Self::TruthTest(value) => value.get_type(),
            Self::Distinct(value) => value.get_type(),
            Self::Membership(value) => value.get_type(),
            Self::SubLink(sub_link_expr) => sub_link_expr.get_type(),
            Self::Exists(value) => value.get_type(),
            Self::ArraySubquery(value) => value.get_type(),
            Self::Coalesce(coalesce_expr) => coalesce_expr.get_type(),
            Self::Row(row) => Some(row.get_type()),
            Self::WholeRow(row) => row.get_type(),
            Self::MinMax(min_max_expr) => min_max_expr.get_type(),
            Self::Collate(collate_expr) => collate_expr.get_type(),
            Self::Document(value) => value.get_type(),
            Self::SqlValue(sql_value_expr) => sql_value_expr.get_type(),
            Self::Constrained(value) => value.single_type(),
            Self::Param(param_ref) => param_ref.get_type(),
            Self::NamedArg(named_arg_expr) => named_arg_expr.get_type(),
            Self::Indirection(ind) => ind.get_type(),
            Self::ImplicitCast(ice) => ice.get_type(),
            Self::Array(arr) => arr.get_type(),
            Self::Grouping(_) => Some(PgBuiltInType::int4()),
            Self::MergeAction => Some(PgBuiltInType::text()),
            Self::Unexpected(_node) => None,
            Self::ColumnRef(cr) => cr.get_type(),
            Self::List(_) | Self::Raise(_) => None,
        }
    }

    /// determine expression value is nullable
    #[must_use]
    pub fn is_not_null(&self) -> Option<bool> {
        match self {
            Self::SourceColumn(value) => value.is_not_null(),
            Self::Const(scalar_const_expr) => scalar_const_expr.is_not_null(),
            Self::FuncCall(func_call_expr) => func_call_expr.is_not_null(),
            Self::Arith(arith_expr) => arith_expr.is_not_null(),
            Self::TypeCast(type_cast_expr) => type_cast_expr.is_not_null(),
            Self::Case(case_expr) => case_expr.is_not_null(),
            Self::Boolean(boolean_expr) => boolean_expr.is_not_null(),
            Self::NullTest(null_test_expr) => null_test_expr.is_not_null(),
            Self::TruthTest(value) => value.is_not_null(),
            Self::Distinct(value) => value.is_not_null(),
            Self::Membership(value) => value.is_not_null(),
            Self::SubLink(sub_link_expr) => sub_link_expr.is_not_null(),
            Self::Exists(value) => value.is_not_null(),
            Self::ArraySubquery(value) => value.is_not_null(),
            Self::Coalesce(coalesce_expr) => coalesce_expr.is_not_null(),
            Self::Row(_) => Some(true),
            Self::WholeRow(row) => row.is_not_null(),
            Self::MinMax(min_max_expr) => min_max_expr.is_not_null(),
            Self::Collate(collate_expr) => collate_expr.is_not_null(),
            Self::Document(value) => value.is_not_null(),
            Self::SqlValue(sql_value_expr) => sql_value_expr.is_not_null(),
            Self::Constrained(value) => value.is_not_null(),
            Self::Param(param_ref) => param_ref.is_not_null(),
            Self::NamedArg(named_arg_expr) => named_arg_expr.is_not_null(),
            Self::Indirection(ind) => ind.is_not_null(),
            Self::ImplicitCast(ice) => ice.is_not_null(),
            Self::Array(arr) => arr.is_not_null(),
            Self::Grouping(_) | Self::MergeAction => Some(true),
            Self::Unexpected(_node) => None,
            Self::ColumnRef(cr) => cr.is_not_null(),
            Self::List(_) | Self::Raise(_) => None,
        }
    }
}

#[cfg(test)]
mod test_get_type_and_is_not_null {
    use crate::sem::{
        PgBuiltInType,
        scalar_expr::{ScalarConstExpr, SemScalarExpr},
    };

    #[test]
    fn get_type_and_is_not_null_for_const() {
        let int_expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(10));
        let null_expr = SemScalarExpr::Const(ScalarConstExpr::Null);

        assert_eq!(int_expr.get_type(), Some(PgBuiltInType::int4()));
        assert_eq!(int_expr.is_not_null(), Some(true));
        assert_eq!(null_expr.get_type(), None);
        assert_eq!(null_expr.is_not_null(), Some(false));
    }
}

impl SemScalarExpr {
    /// Return the bound source column definition, if this expression references one.
    #[must_use]
    pub fn get_column_def(&self) -> Option<ColumnDefinition> {
        match self {
            Self::SourceColumn(value) => Some(value.definition()),
            Self::ColumnRef(c) => c.get_column_def().clone(),
            Self::Array(_)
            | Self::Const(_)
            | Self::Arith(_)
            | Self::Case(_)
            | Self::Boolean(_)
            | Self::NullTest(_)
            | Self::SubLink(_)
            | Self::Coalesce(_)
            | Self::MinMax(_)
            | Self::Collate(_)
            | Self::SqlValue(_)
            | Self::NamedArg(_)
            | Self::Indirection(_)
            | Self::ImplicitCast(_)
            | Self::Unexpected(_)
            | Self::TypeCast(_)
            | Self::FuncCall(_)
            | Self::Param(_)
            | Self::Constrained(_)
            | Self::Exists(_)
            | Self::Document(_)
            | Self::ArraySubquery(_)
            | Self::Membership(_)
            | Self::Distinct(_)
            | Self::TruthTest(_)
            | Self::Grouping(_)
            | Self::MergeAction
            | Self::Raise(_)
            | Self::WholeRow(_)
            | Self::Row(_)
            | Self::List(_) => None,
        }
    }

    pub(crate) fn projection_name(&self, ast: &AstExpr, context: &impl ParseContext) -> String {
        if context.dialect() == Dialect::postgres() {
            self.postgres_strong_projection_name().unwrap_or_else(|| {
                if let Some(name) = ast.postgres_sql_value_projection_name() {
                    name.to_owned()
                } else {
                    ast.postgres_weak_projection_name()
                        .unwrap_or_default()
                        .to_owned()
                }
            })
        } else {
            self.get_column_name()
        }
    }

    // PostgreSQL allows a CASE or cast to replace a weak name from its
    // operand. Names from references, functions and constructors win.
    fn postgres_strong_projection_name(&self) -> Option<String> {
        match self {
            // PostgreSQL treats a scalar subquery's default label as strong too.
            Self::SubLink(query) => Some(query.output_name()),
            Self::Case(value) => value.postgres_strong_projection_name(),
            Self::Coalesce(value) => Some(value.join_key_name().unwrap_or("coalesce").to_owned()),
            Self::TypeCast(value) => value
                .projection_operand()
                .0
                .postgres_strong_projection_name(),
            Self::Indirection(value) => value.postgres_strong_projection_name(),
            Self::Collate(value) => value.argument().postgres_strong_projection_name(),
            Self::ImplicitCast(value) => value
                .projection_operand()
                .0
                .postgres_strong_projection_name(),
            Self::SqlValue(_) | Self::Unexpected(_) => None,
            _ => {
                let name = self.get_column_name();
                if name.is_empty() { None } else { Some(name) }
            }
        }
    }

    pub(super) fn constructor_projection_name(&self) -> Option<&'static str> {
        match self {
            Self::Array(_) | Self::ArraySubquery(_) => Some("array"),
            Self::Row(_) => Some("row"),
            Self::TypeCast(value) => value.constructor_projection_name(),
            _ => None,
        }
    }

    /// Return the semantic name, or an empty string for an unnamed expression.
    #[must_use]
    pub fn get_column_name(&self) -> String {
        match self {
            Self::SourceColumn(value) => value.name().as_str().to_owned(),
            Self::Const(_scalar_const_expr) => String::new(),
            Self::ColumnRef(cr) => cr.get_column_name().to_string(),
            Self::FuncCall(call) => call.name().local_name(),
            Self::Arith(_arith_expr) => String::new(),
            Self::TypeCast(value) => value
                .constructor_projection_name()
                .unwrap_or_default()
                .to_owned(),
            Self::Case(_case_expr) => String::new(),
            Self::Boolean(_boolean_expr) => String::new(),
            Self::NullTest(_null_test_expr) => String::new(),
            Self::TruthTest(_) | Self::Distinct(_) | Self::Membership(_) => String::new(),
            Self::SubLink(query) => query.output_name(),
            Self::Exists(_) => String::new(),
            Self::Coalesce(coalesce_expr) => coalesce_expr.join_key_name().unwrap_or("").to_owned(),
            Self::Row(_) => "row".to_owned(),
            Self::WholeRow(row) => row.qualifier().name().as_str().to_owned(),
            Self::MinMax(value) => value.operation().to_owned(),
            Self::Collate(value) => value.argument().get_column_name(),
            Self::Document(value) => value.name().to_owned(),
            Self::SqlValue(value) => value.column_name().to_owned(),
            Self::Param(_) => String::new(),
            Self::Constrained(value) => value.name().to_owned(),
            Self::NamedArg(named_arg_expr) => named_arg_expr.value().get_column_name(),
            Self::Indirection(value) => value.projection_name().to_owned(),
            Self::ImplicitCast(value) => value.projection_operand().0.get_column_name(),
            Self::Array(_) | Self::ArraySubquery(_) => "array".to_owned(),
            Self::Grouping(_) => "grouping".to_owned(),
            Self::MergeAction => "merge_action".to_owned(),
            Self::Unexpected(_) | Self::List(_) | Self::Raise(_) => String::new(),
        }
    }
}

#[cfg(test)]
mod test_get_column_def_and_name {
    use crate::sem::TableId;
    use crate::{
        names::{AliasName, ColumnName, FullName},
        sem::{
            CastContext, CastDefinition, PgBuiltInType,
            create_table::ColumnDefinition,
            scalar_expr::{
                ColumnReferenceExpr, SemScalarExpr, SqlValueExpr, TableColumnRef, TypeReference,
            },
        },
        test_helpers::TestParseContext,
    };

    fn make_table_column_expr(
        column_name: &str,
        column_type: &TypeReference,
        is_not_null: Option<bool>,
    ) -> SemScalarExpr {
        let alias = AliasName::from("t");
        let column = ColumnName::from(column_name);
        let table_id = TableId::allocate();
        let col_def =
            ColumnDefinition::new(&Some(column.clone()), Some(column_type), is_not_null, &[]);
        let table_column = TableColumnRef::new(&alias, &column, table_id, Some(&col_def), false);
        SemScalarExpr::ColumnRef(ColumnReferenceExpr::TableColumn(table_column))
    }

    #[test]
    fn get_column_def_and_name_from_column_ref() {
        let col_type = PgBuiltInType::int4();
        let expr = make_table_column_expr("col", &col_type, Some(true));

        let col_def = expr.get_column_def().expect("column definition");
        assert_eq!(col_def.get_type_cloned(), Some(col_type));
        assert_eq!(expr.get_column_name(), "col");
    }

    #[test]
    fn sql_value_metadata_through_implicit_casts() {
        let date = SemScalarExpr::sql_value(&SqlValueExpr::CurrentDate);
        let timestamp =
            TypeReference::concrete_type_ref(&FullName::from_local_name("timestamp"), false);
        let timestamptz =
            TypeReference::concrete_type_ref(&FullName::from_local_name("timestamptz"), false);
        let mut context = TestParseContext::default();
        let implicit = Some(CastDefinition::new(CastContext::Implicit));
        context.set_get_implicit_cast_result(
            &date.get_type().unwrap(),
            &timestamp,
            implicit.clone(),
        );
        context.set_get_implicit_cast_result(&timestamp, &timestamptz, implicit);
        let mut cast = date.clone();
        SemScalarExpr::implicit_cast_if_require(&mut context, &timestamp, &mut cast).unwrap();
        SemScalarExpr::implicit_cast_if_require(&mut context, &timestamptz, &mut cast).unwrap();

        assert_eq!(context.reported_problem_count(), 0);
        assert!(matches!(cast, SemScalarExpr::ImplicitCast(_)));
        assert_eq!(date.get_column_name(), "current_date");
        assert_eq!(date.get_column_def(), None);
        assert_eq!(cast.get_column_name(), "current_date");
        assert_eq!(cast.get_column_def(), None);
        assert_eq!(cast.get_type(), Some(timestamptz));
    }
}

impl SemScalarExpr {
    /// Wrap an expression in an implicit cast without catalog conversion metadata.
    #[must_use]
    pub fn wrap_implicit_cast(target_type: &TypeReference, value_expr: &Self) -> Self {
        Self::ImplicitCast(ImplicitCastExpr::new(value_expr, target_type))
    }
}

#[cfg(test)]
mod test_wrap_implicit_cast {
    use crate::sem::{
        PgBuiltInType,
        scalar_expr::{ScalarConstExpr, SemScalarExpr},
    };

    #[test]
    fn wrap_implicit_cast_sets_type() {
        let base_expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(1));
        let target_type = PgBuiltInType::int8();
        let wrapped = SemScalarExpr::wrap_implicit_cast(&target_type, &base_expr);

        match wrapped {
            SemScalarExpr::ImplicitCast(_) => {
                assert_eq!(wrapped.get_type(), Some(target_type));
            }
            _ => panic!("expected implicit cast expression"),
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn implicit_cast_with_conversion(
        context: &mut impl ParseContext,
        target: &TypeReference,
        value: &Self,
        conversion: Option<&ResolvedCast>,
    ) -> Result<Self, AnalysisError> {
        Ok(Self::ImplicitCast(
            ImplicitCastExpr::new(value, target).with_conversion(context, conversion)?,
        ))
    }

    pub(crate) fn wrap_resolved_implicit_cast(
        context: &mut impl ParseContext,
        target: &TypeReference,
        value: &Self,
    ) -> Result<Self, AnalysisError> {
        let conversion = if let Some(source) = value.common_type_input()
            && source != CommonType::unknown()
        {
            context.get_implicit_cast(&source, target)
        } else {
            None
        };
        Self::implicit_cast_with_conversion(context, target, value, conversion.as_ref())
    }

    pub(crate) fn bind_implicit_oid_alias(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let Self::ImplicitCast(cast) = self {
            cast.bind_oid_alias(context)?;
        }
        Ok(())
    }

    pub(super) fn refresh_assignment_cast(
        &mut self,
        context: &impl ParseContext,
        target: &TypeReference,
    ) {
        let Self::ImplicitCast(cast) = self else {
            return;
        };
        let (value, cast_target) = cast.projection_operand();
        if cast_target == target
            && let Some(source) = value.common_type_input()
            && source != CommonType::unknown()
            && let Some(conversion) = context.get_assignment_cast(&source, target)
        {
            cast.set_conversion(context, &conversion);
        }
    }
}

impl SemScalarExpr {
    /// convert expression type with implicit cast
    pub fn implicit_cast_if_require<TParseContext>(
        context: &mut TParseContext,
        result_type: &TypeReference,
        expr: &mut Self,
    ) -> Result<(), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        Self::implicit_cast_resolved(context, result_type, expr)
    }
}

#[cfg(test)]
mod test_implicit_cast_if_require {
    use crate::{
        sem::{
            CastContext, CastDefinition, PgBuiltInType,
            scalar_expr::{ScalarConstExpr, SemScalarExpr},
        },
        test_helpers::TestParseContext,
    };

    #[test]
    fn implicit_cast_if_require_no_change_when_same_type() {
        let mut context = TestParseContext::default();
        let target_type = PgBuiltInType::int4();
        let mut expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(3));

        SemScalarExpr::implicit_cast_if_require(&mut context, &target_type, &mut expr)
            .expect("implicit cast check");

        assert!(matches!(expr, SemScalarExpr::Const(_)));
        assert_eq!(context.reported_problem_count(), 0);
    }

    #[test]
    fn implicit_cast_if_require_wraps_on_available_cast() {
        let mut context = TestParseContext::default();
        let source_type = PgBuiltInType::int4();
        let target_type = PgBuiltInType::int8();
        context.set_get_implicit_cast_result(
            &source_type,
            &target_type,
            Some(CastDefinition::new(CastContext::Implicit)),
        );

        let mut expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(3));
        SemScalarExpr::implicit_cast_if_require(&mut context, &target_type, &mut expr)
            .expect("implicit cast check");

        assert!(matches!(expr, SemScalarExpr::ImplicitCast(_)));
        assert_eq!(expr.get_type(), Some(target_type));
        assert_eq!(context.reported_problem_count(), 0);
    }

    #[test]
    fn implicit_cast_if_require_reports_when_missing_cast() {
        let mut context = TestParseContext::default();
        let target_type = PgBuiltInType::int8();
        let mut expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(3));

        SemScalarExpr::implicit_cast_if_require(&mut context, &target_type, &mut expr)
            .expect("implicit cast check");

        assert!(matches!(expr, SemScalarExpr::Const(_)));
        assert_eq!(context.reported_problem_count(), 1);
    }
}

impl SemScalarExpr {
    pub(crate) fn implicit_cast_resolved<TContext: ParseContext>(
        context: &mut TContext,
        result_type: &TypeReference,
        expr: &mut Self,
    ) -> Result<(), AnalysisError> {
        let Some(ty) = expr.get_type() else {
            return Ok(());
        };
        if &ty == result_type {
            return Ok(());
        }

        let Some(cast) = context.get_implicit_cast(&ty, result_type) else {
            context.report_analysis_problem(AnalysisProblem::implicit_cast_not_found(
                &ty,
                result_type,
            ))?;
            return Ok(());
        };
        if !cast.is_no_conversion() {
            *expr = Self::implicit_cast_with_conversion(context, result_type, expr, Some(&cast))?;
        }
        Ok(())
    }
}

impl SemScalarExpr {
    /// test expression is array and report
    pub fn require_array<TParseContext>(
        &self,
        context: &mut TParseContext,
    ) -> Result<(), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        self.require_array_resolved(context)
    }
}

#[cfg(test)]
mod test_require_array {
    use crate::{
        sem::{
            PgBuiltInType,
            scalar_expr::{ImplicitCastExpr, ScalarConstExpr, SemScalarExpr},
        },
        test_helpers::TestParseContext,
    };

    #[test]
    fn require_array_reports_for_non_array() {
        let mut context = TestParseContext::default();
        let expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(5));

        expr.require_array(&mut context).expect("require array");
        assert_eq!(context.reported_problem_count(), 1);
    }

    #[test]
    fn require_array_accepts_array_type() {
        let mut context = TestParseContext::default();
        let base_expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(5));
        let array_type = PgBuiltInType::int4().array_type();
        let expr = SemScalarExpr::ImplicitCast(ImplicitCastExpr::new(&base_expr, &array_type));

        expr.require_array(&mut context).expect("require array");
        assert_eq!(context.reported_problem_count(), 0);
    }
}

impl SemScalarExpr {
    pub(crate) fn require_array_resolved<TContext: ParseContext>(
        &self,
        context: &mut TContext,
    ) -> Result<(), AnalysisError> {
        if let Some(ty) = self.get_type()
            && let Some(is_array) = ty.is_array()
            && !is_array
        {
            context.report_analysis_problem(AnalysisProblem::array_required(self, &ty))?;
        }
        Ok(())
    }
}

impl SemScalarExpr {
    /// test fits array index
    pub fn fits_array_index<TParseContext>(
        &self,
        context: &mut TParseContext,
    ) -> Result<(), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        self.fits_array_index_resolved(context)
    }
}

#[cfg(test)]
mod test_fits_array_index {
    use crate::{
        sem::{
            CastContext, CastDefinition, PgBuiltInType,
            scalar_expr::{ScalarConstExpr, SemScalarExpr},
        },
        test_helpers::TestParseContext,
    };

    #[test]
    fn fits_array_index_reports_when_not_castable() {
        let mut context = TestParseContext::default();
        let expr = SemScalarExpr::Const(ScalarConstExpr::String("value".to_string()));

        expr.fits_array_index(&mut context)
            .expect("array index check");
        assert_eq!(context.reported_problem_count(), 1);
    }

    #[test]
    fn fits_array_index_accepts_castable_type() {
        let mut context = TestParseContext::default();
        let int4 = PgBuiltInType::int4();
        context.set_get_implicit_cast_result(
            &int4,
            &int4,
            Some(CastDefinition::new(CastContext::NoConversion)),
        );
        let expr = SemScalarExpr::Const(ScalarConstExpr::new_integer(7));

        expr.fits_array_index(&mut context)
            .expect("array index check");
        assert_eq!(context.reported_problem_count(), 0);
    }
}

impl SemScalarExpr {
    pub(crate) fn fits_array_index_resolved<TContext: ParseContext>(
        &self,
        context: &mut TContext,
    ) -> Result<(), AnalysisError> {
        if let Some(ty) = self.get_type()
            && ty != PgBuiltInType::int4()
            && context
                .get_assignment_cast(&ty, &PgBuiltInType::int4())
                .is_none()
        {
            context
                .report_analysis_problem(AnalysisProblem::array_index_type_mismatch(self, &ty))?;
        }
        Ok(())
    }
}

impl ListExpr {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for expression in &mut self.0 {
            expression.walk(visitor)?;
        }
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        for expression in &self.0 {
            expression.visit(visitor)?;
        }
        Ok(())
    }
}

impl SemScalarExpr {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        with_stack(|| self.walk_body(visitor))?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.visit_with_column_kind(visitor, ColumnReferenceKind::Expression)
    }

    pub(crate) fn visit_with_column_kind<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        with_stack(|| self.visit_body(visitor, kind))?;
        Ok(())
    }
}

impl SemScalarExpr {
    fn walk_body<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        visitor.enter_expression(self)?;
        match self {
            Self::SourceColumn(value) => value.walk(visitor)?,
            Self::Grouping(v) => v.walk(visitor)?,
            Self::Array(v) => v.walk(visitor)?,
            Self::FuncCall(v) => v.walk(visitor)?,
            Self::NamedArg(v) => v.walk(visitor)?,
            Self::Arith(v) => v.walk(visitor)?,
            Self::TypeCast(v) => v.walk(visitor)?,
            Self::Case(v) => v.walk(visitor)?,
            Self::Boolean(v) => v.walk(visitor)?,
            Self::NullTest(v) => v.walk(visitor)?,
            Self::TruthTest(value) => value.walk(visitor)?,
            Self::Distinct(value) => value.walk(visitor)?,
            Self::Membership(value) => value.walk(visitor)?,
            Self::SubLink(v) => v.walk(visitor)?,
            Self::Exists(value) => value.walk(visitor)?,
            Self::ArraySubquery(value) => value.walk(visitor)?,
            Self::Coalesce(v) => v.walk(visitor)?,
            Self::Collate(v) => v.walk(visitor)?,
            Self::Document(value) => value.walk(visitor)?,
            Self::Row(v) => v.walk(visitor)?,
            Self::WholeRow(v) => v.walk(visitor)?,
            Self::MinMax(v) => v.walk(visitor)?,
            Self::Constrained(v) => v.walk(visitor)?,
            Self::Indirection(v) => v.walk(visitor)?,
            Self::ImplicitCast(v) => v.walk(visitor)?,
            Self::List(v) => v.walk(visitor)?,
            Self::Raise(value) => {
                if let Some(message) = value.message_mut() {
                    message.walk(visitor)?;
                }
            }
            Self::Const(_)
            | Self::ColumnRef(_)
            | Self::SqlValue(_)
            | Self::Param(_)
            | Self::MergeAction
            | Self::Unexpected(_) => {}
        }
        visitor.expression(self)
    }
    fn visit_body<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        if let Self::ColumnRef(reference) = self {
            reference.visit_reference(visitor, kind)?;
        }
        visitor.enter_expression(self)?;
        match self {
            Self::SourceColumn(value) => value.visit(visitor)?,
            Self::Grouping(v) => v.visit(visitor)?,
            Self::Array(v) => v.visit(visitor)?,
            Self::FuncCall(v) => v.visit(visitor)?,
            Self::NamedArg(v) => v.visit(visitor)?,
            Self::Arith(v) => v.visit(visitor)?,
            Self::TypeCast(v) => v.visit(visitor)?,
            Self::Case(v) => v.visit(visitor)?,
            Self::Boolean(v) => v.visit(visitor)?,
            Self::NullTest(v) => v.visit(visitor)?,
            Self::TruthTest(value) => value.visit(visitor)?,
            Self::Distinct(value) => value.visit(visitor)?,
            Self::Membership(value) => value.visit(visitor)?,
            Self::SubLink(v) => v.visit(visitor)?,
            Self::Exists(value) => value.visit(visitor)?,
            Self::ArraySubquery(value) => value.visit(visitor)?,
            Self::Coalesce(v) => v.visit(visitor)?,
            Self::Collate(v) => v.visit(visitor)?,
            Self::Document(value) => value.visit(visitor)?,
            Self::Row(v) => v.visit(visitor)?,
            Self::WholeRow(v) => v.visit(visitor)?,
            Self::MinMax(v) => v.visit(visitor)?,
            Self::Constrained(v) => v.visit(visitor)?,
            Self::Indirection(v) => v.visit(visitor)?,
            Self::ImplicitCast(v) => v.visit(visitor)?,
            Self::List(v) => v.visit(visitor)?,
            Self::Raise(value) => {
                if let Some(message) = value.message() {
                    message.visit(visitor)?;
                }
            }
            Self::Const(_)
            | Self::ColumnRef(_)
            | Self::SqlValue(_)
            | Self::Param(_)
            | Self::MergeAction
            | Self::Unexpected(_) => {}
        }
        visitor.expression(self)
    }
}

impl SemScalarExpr {
    /// Preserve a supplied argument name without resolving a formal parameter.
    pub fn named_argument(name: &str, value: &Self, span: &Option<StringSpan>) -> Self {
        Self::NamedArg(NamedArgExpr::new(name, value, span))
    }
    /// Array/composite access, including a parameter-dependent analyzed binding.
    pub fn as_indirection(&self) -> Option<&IndirectionExpr> {
        match self {
            Self::Indirection(value) => Some(value),
            Self::Constrained(value) => value.indirection(),
            _ => None,
        }
    }
    /// Function invocation retained independently of signature resolution.
    pub const fn as_function_call(&self) -> Option<&FuncCallExpr> {
        match self {
            Self::FuncCall(value) => Some(value),
            _ => None,
        }
    }
    /// Supplied named argument, if this expression is an argument wrapper.
    pub const fn as_named_argument(&self) -> Option<&NamedArgExpr> {
        match self {
            Self::NamedArg(value) => Some(value),
            _ => None,
        }
    }
    pub(crate) fn binary_argument(&self, index: usize) -> Option<&Self> {
        match self {
            Self::Arith(value) => value.binary_argument(index),
            Self::Constrained(value) => value.arguments().get(index),
            _ => None,
        }
    }
    pub(crate) fn needs_type_inference(&self) -> bool {
        self.constraint_node().is_some() && self.get_type().is_none()
    }
    pub(crate) const fn is_unconstrained_parameter(&self) -> bool {
        match self {
            Self::Param(value) => value.constraint().is_any(),
            _ => false,
        }
    }
    pub(crate) fn apply_constraints(
        &mut self,
        context: &mut impl ParseContext,
        constraints: &ParameterConstraints,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Param(value) => value.apply_constraints(constraints),
            Self::Constrained(value) => value.apply_constraints(constraints),
            Self::MinMax(value) => value.apply_constraints(context, constraints)?,
            Self::Array(value) => value.apply_constraints(context, constraints)?,
            Self::ArraySubquery(value) => value.apply_constraints(constraints),
            Self::Case(value) => value.apply_constraints(context, constraints)?,
            Self::TruthTest(value) => value.apply_constraints(context, constraints)?,
            Self::Distinct(value) => value.apply_constraints(constraints),
            Self::Membership(value) => value.apply_constraints(context, constraints)?,
            Self::Coalesce(value) => value.apply_constraints(context, constraints)?,
            _ => {}
        }
        Ok(())
    }
    pub(crate) fn with_parameter_location(mut self, location: Option<StringSpan>) -> Self {
        if let Self::Param(value) = &mut self {
            *value = value.clone().with_location(location);
        }
        self
    }

    pub(crate) fn collect_constraints(
        &mut self,
        parameters: &mut ParameterResolution<'_>,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let replacement = match self {
            Self::Param(value) => Some(parameters.parameter_occurrence(value, context)),
            Self::ColumnRef(_) => parameters.column(self),
            Self::Arith(value) => value.collect_constraints(parameters, context)?,
            Self::FuncCall(value) => value.collect_constraints(parameters, context)?,
            Self::TypeCast(value) => value.collect_constraints(parameters, context)?,
            Self::Boolean(value) => value.collect_constraints(parameters, context),
            Self::NullTest(value) => value.collect_constraints(parameters),
            Self::Membership(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::Distinct(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::TruthTest(value) => {
                value.collect_constraints(parameters, context);
                None
            }
            Self::SubLink(_) => parameters.scalar_result(self),
            // Child constraints are collected by traversal; EXISTS has its own boolean type.
            Self::Exists(_) => None,
            Self::ArraySubquery(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::Case(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::Array(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::MinMax(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::Coalesce(value) => {
                value.collect_constraints(parameters, context)?;
                None
            }
            Self::Indirection(value) => value.collect_constraints(parameters, context),
            _ => None,
        };
        if let Some(mut replacement) = replacement {
            if let Self::TypeCast(cast) = self {
                replacement.retain_cast_binding(cast);
            }
            if let Self::Arith(operator) = self
                && let Some(binding) = operator.binding()
            {
                replacement.retain_operator_binding(binding);
            }
            *self = replacement;
        }
        Ok(())
    }
}

impl SemScalarExpr {
    /// Ordered analyzed fields of an anonymous SQL row constructor.
    pub const fn as_row(&self) -> Option<&RowExpr> {
        if let Self::Row(row) = self {
            Some(row)
        } else {
            None
        }
    }

    pub(super) fn row_constructor(&self) -> Option<&RowExpr> {
        match self {
            Self::Row(value) => Some(value),
            Self::Indirection(value) => value.row_constructor(),
            Self::TypeCast(value) => value.record_operand()?.row_constructor(),
            Self::Constrained(value) => value.indirection()?.row_constructor(),
            _ => None,
        }
    }

    pub(crate) fn validate_scalar_value(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if matches!(self, Self::List(_))
            || (context.dialect() == Dialect::sqlite() && self.as_row().is_some())
        {
            context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::scalar_value_required(),
            ))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_sqlite_projection_keeps_scalar_grouping_and_rejects_rows {
    #[cfg(feature = "sqlite")]
    use crate::{ast::Dialect, test_helpers::query::resolve};

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    #[case::scalar("SELECT (1)", false)]
    #[case::row("SELECT (1,2)", true)]
    fn sqlite_projection_keeps_scalar_grouping_and_rejects_rows(
        #[case] sql: &str,
        #[case] invalid: bool,
    ) {
        let oracle = rusqlite::Connection::open_in_memory().unwrap();
        assert_eq!(oracle.prepare(sql).is_err(), invalid);
        let (query, context) = resolve(sql, Dialect::sqlite(), false).unwrap();
        let value = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        assert_eq!(value.as_row().is_some(), invalid);
        assert_eq!(context.reported_problem_count() > 0, invalid);
    }

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    #[case::nested_row("SELECT ((1,2),3) IN (SELECT 1,3)")]
    #[case::cast("SELECT CAST((1,2) AS TEXT)")]
    #[case::nested_cast("SELECT CAST(CAST((1,2) AS TEXT) AS TEXT)")]
    #[case::unary_plus("SELECT +(1,2)")]
    #[case::null_test("SELECT (1,2) IS NULL")]
    #[case::not("SELECT NOT (1,2)")]
    #[case::and("SELECT (1,2) AND 1")]
    #[case::truth_test("SELECT (1,2) IS TRUE")]
    #[case::collate("SELECT (1,2) COLLATE binary")]
    #[case::parameter("SELECT CAST((?1,2) AS TEXT)")]
    #[case::coalesce("SELECT coalesce((1,2), 3)")]
    #[case::case_result("SELECT CASE WHEN 1 THEN (1,2) ELSE 3 END")]
    #[case::case_condition("SELECT CASE WHEN (1,2) THEN 1 ELSE 3 END")]
    #[case::case_argument("SELECT CASE (1,2) WHEN 1 THEN 2 END")]
    #[case::case_default("SELECT CASE WHEN 1 THEN 2 ELSE (1,2) END")]
    fn sqlite_scalar_consumers_reject_row_operands(#[case] sql: &str) {
        let oracle = rusqlite::Connection::open_in_memory().unwrap();
        assert!(oracle.prepare(sql).is_err(), "{sql}");
        let (_, context) = resolve(sql, Dialect::sqlite(), false).unwrap();
        assert!(
            context
                .reported_problems()
                .iter()
                .any(|problem| problem.code() == "query_scalar_value_required"),
            "{sql}: {:?}",
            context.reported_problems()
        );
    }
}

impl SemScalarExpr {
    /// Membership predicate, including analyzed list or query operands.
    pub fn as_membership(&self) -> Option<&MembershipExpr> {
        match self {
            Self::Membership(value) => Some(value),
            _ => None,
        }
    }
    pub(crate) fn membership(value: MembershipExpr) -> Self {
        Self::Membership(Box::new(value))
    }
    pub(crate) const fn is_membership_row(&self) -> bool {
        matches!(self, Self::Row(_))
    }
    pub(crate) fn membership_fields(&self) -> &[Self] {
        match self {
            Self::Row(value) => &value.0,
            _ => std::slice::from_ref(self),
        }
    }
    pub(crate) fn requires_argument_type(&self) -> bool {
        if let Some(named) = self.as_named_argument() {
            return named.value().requires_argument_type();
        }
        self.get_type().is_none() && !self.as_const().is_some_and(ScalarConstExpr::is_null)
    }
    /// SQLite builtin LIKE predicate with its analyzed value, pattern and escape.
    pub const fn as_sqlite_like(&self) -> Option<&SqliteLikeExpr> {
        match self {
            Self::Arith(value) => value.as_sqlite_like(),
            _ => None,
        }
    }

    pub(crate) const fn arithmetic(value: ArithExpr) -> Self {
        Self::Arith(value)
    }
}

impl SemScalarExpr {
    pub(in crate::sem) fn index_column_name(&self) -> Option<&ColumnName> {
        if let Self::ColumnRef(value) = self {
            value.index_column_name()
        } else {
            None
        }
    }

    pub(in crate::sem) fn canonicalize_index_binding(&mut self) {
        if let Self::ColumnRef(value) = self {
            value.canonicalize_index_binding();
        }
    }

    pub(crate) fn walk_assignment_target<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Self::Indirection(target) = self {
            target.walk_assignment_target(visitor)?;
        }
        visitor.assignment_target(self);
        Ok(())
    }
    pub(crate) fn visit_assignment_target<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.visit_assignment_with_column_kind(visitor, ColumnReferenceKind::Assignment)
    }

    pub(crate) fn visit_assignment_with_column_kind<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        if let Self::ColumnRef(reference) = self {
            reference.visit_reference(visitor, kind)?;
        }
        if let Self::Indirection(target) = self {
            target.visit_assignment_target(visitor, kind)?;
        }
        visitor.assignment_target(self);
        Ok(())
    }
}

impl SemScalarExpr {
    pub(crate) fn resolve_between(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let Self::Arith(value) = self
            && let Some(resolved) = value.resolve_between(context)?
        {
            *self = resolved;
        }
        Ok(())
    }
}

impl SemScalarExpr {
    // Unknown literals are SQL input values, not typed text operands. A known
    // peer supplies the comparison target; two literals use string comparison.
    pub(crate) fn comparison_literal_operands(
        context: &impl ParseContext,
        overloads: Option<&[BinaryOperatorDefinition]>,
        left: Self,
        right: Self,
    ) -> (Self, Self) {
        let left_unknown = Self::common_type_input(&left) == Some(CommonType::unknown());
        let right_unknown = Self::common_type_input(&right) == Some(CommonType::unknown());
        let left_target = if right_unknown {
            Some(PgBuiltInType::text())
        } else {
            right.get_type()
        };
        let right_target = if left_unknown {
            Some(PgBuiltInType::text())
        } else {
            left.get_type()
        };
        let left = if left_unknown && let Some(ty) = left_target {
            Self::wrap_implicit_cast(
                &Self::comparison_literal_target(context, overloads, &ty),
                &left,
            )
        } else {
            left
        };
        let right = if right_unknown && let Some(ty) = right_target {
            Self::wrap_implicit_cast(
                &Self::comparison_literal_target(context, overloads, &ty),
                &right,
            )
        } else {
            right
        };
        (left, right)
    }

    fn comparison_literal_target(
        context: &impl ParseContext,
        overloads: Option<&[BinaryOperatorDefinition]>,
        known: &TypeReference,
    ) -> TypeReference {
        // PostgreSQL tries (domain, domain) before reducing a domain paired
        // with an unknown literal to its base. Retain the original signature.
        if overloads.is_some_and(|overloads| {
            BinaryCastCandidate::exact_pair(context, overloads, known).is_some()
        }) {
            known.clone()
        } else {
            CommonType::base_type(context, known)
        }
    }
}

#[cfg(test)]
mod test_domain_comparison_literals {
    use crate::{
        sem::{PgBuiltInType, ScalarConstExpr, SemScalarExpr},
        test_helpers::domain_casts,
    };

    #[rstest::rstest]
    fn unknown_literal_checks_domain_exact_signature_before_base(
        #[values(false, true)] domain_overload: bool,
        #[values(false, true)] domain_left: bool,
    ) {
        let mut context = domain_casts::context();
        let domain = domain_casts::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        let mut operators = domain_casts::operators(&domain);
        if !domain_overload {
            operators.remove(0);
        }
        let known = SemScalarExpr::wrap_implicit_cast(
            &domain,
            &SemScalarExpr::new_const(ScalarConstExpr::new_integer(1)),
        );
        let unknown = SemScalarExpr::new_const(ScalarConstExpr::string("1"));
        let (left, right) = if domain_left {
            (known, unknown)
        } else {
            (unknown, known)
        };
        let (left, right) =
            SemScalarExpr::comparison_literal_operands(&context, Some(&operators), left, right);
        let literal = if domain_left { right } else { left };
        assert_eq!(
            literal.get_type(),
            Some(if domain_overload {
                domain
            } else {
                PgBuiltInType::int4()
            })
        );
    }
}

impl SemScalarExpr {
    pub(crate) fn invalid_from_scalar(
        &self,
        context: &impl ContextParseContext,
        allow_set: bool,
    ) -> bool {
        if let Self::FuncCall(call) = self {
            call.invalid_from(context, allow_set)
        } else {
            false
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn table_root_depth(&self) -> (usize, bool) {
        match self {
            Self::TypeCast(cast) => cast.table_root_depth(),
            Self::FuncCall(_) => (1, false),
            _ => (0, false),
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn explicit_cast_operand(&self) -> Option<&Self> {
        if let Self::TypeCast(cast) = self {
            Some(cast.projection_operand().0)
        } else {
            None
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn placement_result_type(&self) -> Option<TypeReference> {
        match self {
            Self::FuncCall(call) => call.placement_result_type(),
            _ => self.get_type(),
        }
    }
}

impl SemScalarExpr {
    pub(crate) const fn access_reference(&self) -> Option<&ColumnReferenceExpr> {
        if let Self::ColumnRef(reference) = self {
            Some(reference)
        } else {
            None
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn finalize_bindings(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Constrained(value) => value.finalize_bindings(context)?,
            Self::Array(value) => value.refresh_element_casts(context),
            Self::Membership(value) => value.finalize_comparisons(context)?,
            _ => {}
        }
        Ok(())
    }
}

impl SemScalarExpr {
    pub(crate) fn function_call_snapshot(&self) -> Option<FuncCallExpr> {
        if let Self::Constrained(value) = self {
            value.function_call()
        } else {
            self.as_function_call().cloned()
        }
    }
}

// Analysis owned by the semantic definitions in this module.

impl SemScalarExpr {
    pub(crate) fn from_ast_view_default_definition(
        ast: &AstAlterDefinition,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, ResolutionFailure> {
        match ast {
            AstAlterDefinition::None => Ok(None),
            AstAlterDefinition::Expression(value) => {
                Self::from_ast_view_default_expression(value, context)
            }
            _ => {
                AnalysisError::raise_unexpected_input("view default expression").map_err(Into::into)
            }
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn from_ast_view_default_expression(
        ast: &AstExpr,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, ResolutionFailure> {
        Self::from_ast(
            ast,
            context,
            &ScalarAnalysisContext::new(&WithClause::default(), &FromClause::default()),
        )
        .map(Some)
        .map_err(Into::into)
    }
}

impl SemScalarExpr {
    pub(crate) fn projection_expression(
        &self,
        bindings: &WildcardQualifiers,
        context: &impl ParseContext,
    ) -> Result<AstExpr, WildcardRewriteError> {
        with_stack(|| match self {
            Self::ColumnRef(value) => value.projection_expression(bindings, context),
            Self::Coalesce(value) => value.projection_expression(bindings, context),
            Self::ImplicitCast(value) => value.projection_expression(bindings, context),
            Self::TypeCast(value) => value.projection_expression(bindings, context),
            _ => Err(WildcardRewriteError::invalid(
                "resolved wildcard expression has no executable projection representation",
            )),
        })
    }
    pub(crate) fn projection_cast(
        &self,
        target: &TypeReference,
        bindings: &WildcardQualifiers,
        context: &impl ParseContext,
    ) -> Result<AstExpr, WildcardRewriteError> {
        let name = target
            .effective_name(context)
            .filter(|_| !target.is_dynamic())
            .ok_or_else(|| {
                WildcardRewriteError::invalid("wildcard cast target has no SQL type name")
            })?;
        let expression = self.projection_expression(bindings, context)?;
        let target =
            TypeName::projection(&Name::from_full_name(name), target.is_array() == Some(true));
        Ok(AstExpr::projection_cast(&expression, &target))
    }
}

impl SemScalarExpr {
    pub(crate) fn finish_inference(&mut self) {
        match self {
            Self::Param(value) => value.finish_inference(),
            Self::Constrained(value) => value.finish_inference(),
            Self::MinMax(value) => value.finish_inference(),
            Self::Array(value) => value.finish_inference(),
            Self::ArraySubquery(value) => value.finish_inference(),
            Self::Case(value) => value.finish_inference(),
            Self::TruthTest(value) => value.finish_inference(),
            Self::Distinct(value) => value.finish_inference(),
            Self::Membership(value) => value.finish_inference(),
            Self::Coalesce(value) => value.finish_inference(),
            _ => {}
        }
    }
}

impl SemScalarExpr {
    /// Serialize the retained SQL definition independently of the semantic encoding.
    #[must_use]
    pub const fn definition(&self) -> impl ::serde::Serialize + '_ {
        DefinitionRef::new(self)
    }

    /// Serialize the retained definition with effective catalog names for bound identities.
    #[must_use]
    pub fn definition_in<'a>(
        &'a self,
        catalog: &'a dyn BaseParseContext,
    ) -> impl ::serde::Serialize + 'a {
        DefinitionRef::with_catalog(self, Some(catalog))
    }
}

crate::sem::definition::definition_enum!(SemScalarExpr {
    plain: [Const, SqlValue, Unexpected],
    nested: [
        SourceColumn,
        WholeRow,
        Row,
        Array,
        ArraySubquery,
        Document,
        ColumnRef,
        FuncCall,
        Grouping,
        Arith,
        TypeCast,
        Case,
        Boolean,
        NullTest,
        TruthTest,
        Distinct,
        Membership,
        SubLink,
        Exists,
        Coalesce,
        MinMax,
        Collate,
        Param,
        Constrained,
        NamedArg,
        Indirection,
        List,
        Raise
    ],
    transparent: [ImplicitCast],
    unit: [MergeAction],
});

crate::sem::definition::definition_newtype!(ListExpr);

crate::sem::definition::definition_newtype!(RowExpr);
