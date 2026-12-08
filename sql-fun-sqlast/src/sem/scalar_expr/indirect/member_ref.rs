use crate::{
    names::ColumnName,
    sem::{
        AnalysisError, ColumnRename, ParseContext, SemScalarExpr, TypeReference,
        parameter_resolution::ParameterResolution,
        scalar_expr::{RowExpr, indirect::IndirectionExpr},
        traversal::{ColumnReferenceKind, SemanticVisitor, SemanticVisitorMut},
    },
};

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MemberRef {
    /// composite type
    base: SemScalarExpr,
    /// accessing member
    member: String,
    /// member type
    member_type: Option<TypeReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    member_not_null: Option<bool>,
}

impl MemberRef {
    pub(super) fn rename_column(&mut self, rename: &ColumnRename) {
        if self.base.get_type().is_some_and(|ty| {
            ty == TypeReference::concrete_type_ref(rename.table().full_name(), false)
        }) && self
            .base
            .as_whole_row()
            .is_none_or(|row| row.has_renamed_field(rename))
        {
            let mut name = ColumnName::from(self.member.as_str());
            rename.rename_name(&mut name);
            self.member = name.as_str().to_owned();
        }
    }

    pub const fn new(
        base: SemScalarExpr,
        member: String,
        member_type: Option<TypeReference>,
        member_not_null: Option<bool>,
    ) -> Self {
        Self {
            base,
            member,
            member_type,
            member_not_null,
        }
    }
    pub fn base_is_not_null(&self) -> Option<bool> {
        match (self.base.is_not_null(), self.member_not_null) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        }
    }
}

#[cfg(test)]
mod test_occurrence_member_preserves_source_nullability {
    use crate::test_helpers::{query::expression, query_whole_rows as test_helpers};

    #[rstest::rstest]
    #[case::direct("SELECT (r.*).x FROM t AS r(x)", true)]
    #[case::outer("SELECT (r.*).x FROM t AS a LEFT JOIN t AS r(x) ON false", false)]
    #[case::outer_star("SELECT (r.*).* FROM t AS a LEFT JOIN t AS r(x) ON false", false)]
    fn occurrence_member_preserves_source_nullability(#[case] sql: &str, #[case] not_null: bool) {
        let (query, context) = test_helpers::alias_query(sql);
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(expression(&query).is_not_null(), Some(not_null));
    }
}

impl MemberRef {
    pub(super) fn row_projection_name(&self) -> &str {
        if self.base.row_constructor().is_some()
            || self.base.constructor_projection_name() == Some("row")
        {
            &self.member
        } else {
            ""
        }
    }

    /// Base expression whose composite field is accessed.
    pub const fn base(&self) -> &SemScalarExpr {
        &self.base
    }

    /// Field identifier after SQL identifier normalization.
    pub fn member(&self) -> &str {
        &self.member
    }

    pub const fn member_type(&self) -> &Option<TypeReference> {
        &self.member_type
    }

    fn test_member_exist<TParseContext>(
        member: &str,
        context: &mut TParseContext,
        source: &SemScalarExpr,
        ty: &TypeReference,
    ) -> Result<(Option<TypeReference>, Option<bool>), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        if let Some(columns) = source.composite_projection_columns(context)
            && let Some(field) = columns.get_column_def(&ColumnName::from(member))
        {
            Ok((field.get_type_cloned(), field.is_not_null()))
        } else {
            if let Some(problem) = ty.member_access_problem(context, member) {
                context.report_analysis_problem(problem)?;
            }
            Ok((None, None))
        }
    }

    pub fn member_reference<TParseContext>(
        source: SemScalarExpr,
        member: String,
        context: &mut TParseContext,
    ) -> Result<IndirectionExpr, AnalysisError>
    where
        TParseContext: ParseContext,
    {
        Self::member_resolved(source, member, context)
    }

    pub(super) fn member_resolved<TContext: ParseContext>(
        source: SemScalarExpr,
        member: String,
        context: &mut TContext,
    ) -> Result<IndirectionExpr, AnalysisError> {
        let (member_type, member_not_null) = if let Some(ty) = &source.get_type() {
            Self::test_member_exist(&member, context, &source, ty)?
        } else {
            (None, None)
        };
        Ok(IndirectionExpr::MemberRef(Box::new(Self::new(
            source,
            member,
            member_type,
            member_not_null,
        ))))
    }
}

#[cfg(test)]
mod test_composite_member_nullability_survives_serialization {
    use crate::{sem::SemScalarExpr, test_helpers::query::table_function_query};

    #[rstest::rstest]
    #[case::not_null("SELECT (ROW(1::integer)).*", Some(true))]
    #[case::nullable("SELECT (ROW(NULL)).*", Some(false))]
    fn composite_member_nullability_survives_serialization(
        #[case] sql: &str,
        #[case] expected: Option<bool>,
    ) {
        let (query, context) = table_function_query(sql, true);
        assert!(context.reported_problems().is_empty());
        let expression = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        assert_eq!(expression.is_not_null(), expected);
        let restored: SemScalarExpr =
            ::serde_json::from_value(::serde_json::to_value(expression).unwrap()).unwrap();
        assert_eq!(restored.is_not_null(), expected);
    }
}

#[cfg(test)]
mod test_view_whole_row_fields_remain_accessible {
    use crate::{
        sem::PgBuiltInType,
        test_helpers::{
            query::expression, query_whole_rows as test_helpers, query_whole_rows::catalog_query,
        },
    };

    #[rstest::rstest]
    #[case::member("SELECT (v.*).n FROM v")]
    #[case::star("SELECT (v.*).* FROM v")]
    fn view_whole_row_fields_remain_accessible(#[case] sql: &str) {
        let (query, context) = test_helpers::view_query(sql);
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(expression(&query).get_type(), Some(PgBuiltInType::int4()));
        assert!(query.result_columns().get_column_at(1).is_none());
    }

    #[test]
    fn view_whole_row_rejects_a_missing_field() {
        let (query, context) = test_helpers::view_query("SELECT (v.*).missing FROM v");
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        assert_eq!(
            context.problems()[0].code(),
            "composite_type_field_not_found"
        );
        assert!(expression(&query).get_type().is_none());
    }

    #[rstest::rstest]
    #[case::view("SELECT (r.*).x FROM v AS r(x)")]
    #[case::table("SELECT (r.*).x FROM t AS r(x)")]
    #[case::derived("SELECT (r.*).x FROM (SELECT 1 AS n) AS r(x)")]
    #[case::quoted(r#"SELECT (r.*)."X" FROM v AS r("X")"#)]
    #[case::function("SELECT (identity_v(r.*)).n FROM v AS r(x)")]
    #[case::nested_member("SELECT ((r.*).x).n FROM nested AS r(x)")]
    fn occurrence_aliases_expose_visible_fields(#[case] sql: &str) {
        let (query, context) = test_helpers::alias_query(sql);
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(expression(&query).get_type(), Some(PgBuiltInType::int4()));
        assert!(query.result_columns().get_column_at(1).is_none());
        assert!(expression(&query).as_indirection().is_some());
    }

    #[rstest::rstest]
    #[case::view_original("SELECT (r.*).n FROM v AS r(x)")]
    #[case::view_missing("SELECT (r.*).missing FROM v AS r(x)")]
    #[case::table_original("SELECT (r.*).n FROM t AS r(x)")]
    #[case::table_missing("SELECT (r.*).missing FROM t AS r(x)")]
    #[case::derived_original("SELECT (r.*).n FROM (SELECT 1 AS n) AS r(x)")]
    #[case::derived_missing("SELECT (r.*).missing FROM (SELECT 1 AS n) AS r(x)")]
    #[case::nested_alias("SELECT ((r.*).x).x FROM nested AS r(x)")]
    #[case::function_alias("SELECT (identity_v(r.*)).x FROM v AS r(x)")]
    #[case::quoted_case(r#"SELECT (r.*).x FROM v AS r("X")"#)]
    fn occurrence_aliases_reject_hidden_and_missing_fields(#[case] sql: &str) {
        let (query, context) = test_helpers::alias_query(sql);
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        assert_eq!(
            context.problems()[0].code(),
            "composite_type_field_not_found"
        );
        assert!(expression(&query).as_indirection().is_some());
        assert!(expression(&query).get_type().is_none());
    }

    #[rstest::rstest]
    #[case::member(
        "SELECT (r.*).x FROM identity(1) r(x)",
        "member_access_requires_composite_type"
    )]
    #[case::star(
        "SELECT (r.*).* FROM identity(1) r(x)",
        "query_star_projection_requires_composite_type"
    )]
    fn scalar_source_fields_do_not_make_a_composite(#[case] sql: &str, #[case] code: &str) {
        let (query, context) = catalog_query(sql);
        assert_eq!(context.reported_problem_count(), 1);
        test_helpers::assert_problem(&context, code);
        assert!(
            query
                .result_columns()
                .get_column_at(0)
                .unwrap()
                .col_type()
                .is_none()
        );
    }
}

#[cfg(test)]
mod domain_member_tests {
    use crate::{
        ast::Dialect,
        context::ParameterTypeHintWrite,
        context::ParseContext,
        names::FullName,
        parse_statements,
        sem::{AnalysisProblem, IndirectionExpr, PgBuiltInType, SemAst},
        test_helpers::{
            column_rename::schema, composite_domains, create_cache_context, dynamic_types::record,
        },
    };

    use std::collections::BTreeMap;

    #[rstest::rstest]
    #[case::known("SELECT ($1::outer_d).item", "leaf_dd", None)]
    #[case::deferred("SELECT ($1).item, $1::outer_d", "leaf_dd", Some("public.outer_d"))]
    #[case::nested(
        "SELECT (($1).item).n, $1::outer_d",
        "scalar_d",
        Some("public.outer_d")
    )]
    fn domain_members_retain_analyzed_operands_and_constraints(
        #[case] sql: &str,
        #[case] field_type: &str,
        #[case] hint: Option<&str>,
        #[values(false, true)] frozen: bool,
    ) {
        let mut cache = create_cache_context();
        let mut context = composite_domains::context(frozen).unwrap();
        context.setup_typehinting(&[hint]).unwrap();
        let analyzed = SemAst::from_ast(
            &parse_statements(sql, Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            context,
            &mut cache,
        )
        .unwrap();
        assert!(
            analyzed.context().problems().is_empty(),
            "{:?}",
            analyzed.context().problems()
        );
        let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let expression = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        assert_eq!(
            expression.get_type(),
            Some(composite_domains::reference(field_type).bind_in(analyzed.context()))
        );
        let IndirectionExpr::MemberRef(member) = expression.as_indirection().unwrap() else {
            panic!("member binding")
        };
        assert_eq!(
            member
                .base()
                .get_type()
                .as_ref()
                .expect("member base type")
                .effective_name(analyzed.context()),
            Some(&FullName::with_schema(
                "public",
                if field_type == "leaf_dd" {
                    "outer_d"
                } else {
                    "leaf_dd"
                }
            ))
        );
        let field_binding = composite_domains::reference(field_type).bind_in(analyzed.context());
        let constraints = analyzed.context().parameter_constraints().clone();
        let source = composite_domains::reference("outer_d").bind_in(analyzed.context());
        drop(analyzed);
        let other =
            composite_domains::owned_domain("other", &composite_domains::reference("outer_row"));
        assert!(!constraints.allows(&BTreeMap::from([(1, other)])));
        assert!(constraints.allows(&BTreeMap::from([(1, source)])));
        assert!(!constraints.allows(&BTreeMap::from([(1, PgBuiltInType::int4())])));
        assert!(constraints.result_column(0).unwrap().allows(&field_binding));
    }

    #[test]
    fn encountered_domain_assignments_prepare_nested_members_after_analysis() {
        let mut cache = create_cache_context();
        let analyzed = SemAst::from_ast(
            &parse_statements("SELECT (($1).item).n, $2::outer_d", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            composite_domains::context(true).unwrap(),
            &mut cache,
        )
        .unwrap();
        let constraints = analyzed.context().parameter_constraints().clone();
        let source = composite_domains::reference("outer_d").bind_in(analyzed.context());
        drop(analyzed);
        assert!(constraints.allows(&BTreeMap::from([(1, source)])));
        assert!(!constraints.allows(&BTreeMap::from([(
            1,
            composite_domains::reference("leaf_dd")
        )])));
        assert!(!constraints.allows(&BTreeMap::from([(
            1,
            composite_domains::reference("arr_d")
        )])));
    }
    #[test]
    fn previously_unknown_owned_domains_keep_nested_parameter_relationships() {
        let mut cache = create_cache_context();
        let analyzed = SemAst::from_ast(
            &parse_statements("SELECT (($1).n).n, ($1).n", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            schema(&[]).unwrap(),
            &mut cache,
        )
        .unwrap();
        let constraints = analyzed.context().parameter_constraints().clone();
        drop(analyzed);
        let inner = composite_domains::owned_domain("inner", &record(&PgBuiltInType::int4()));
        let outer = composite_domains::owned_domain("outer", &record(&inner));
        assert!(constraints.allows(&BTreeMap::from([(1, outer)])));
        assert!(!constraints.allows(&BTreeMap::from([(1, inner)])));
    }

    #[rstest::rstest]
    #[case::missing(
        "SELECT (NULL::leaf_dd).missing",
        "leaf_dd",
        AnalysisProblem::composite_type_field_not_found(
            &composite_domains::reference("leaf_dd"), "missing"
        )
    )]
    #[case::scalar(
        "SELECT (NULL::scalar_d).n",
        "scalar_d",
        AnalysisProblem::member_access_requires_composite_type(
            &FullName::with_schema("public", "scalar_d"), "n"
        )
    )]
    #[case::array(
        "SELECT (NULL::arr_d).n",
        "arr_d",
        AnalysisProblem::member_access_requires_composite_type(
            &FullName::with_schema("public", "arr_d"), "n"
        )
    )]
    #[case::deferred_missing(
        "SELECT ($1).missing, $1::leaf_dd",
        "leaf_dd",
        AnalysisProblem::composite_type_field_not_found(
            &composite_domains::reference("leaf_dd"), "missing"
        )
    )]
    #[case::deferred_scalar(
        "SELECT ($1).n, $1::scalar_d",
        "scalar_d",
        AnalysisProblem::member_access_requires_composite_type(
            &FullName::with_schema("public", "scalar_d"), "n"
        )
    )]
    fn failed_domain_access_retains_semantics(
        #[case] sql: &str,
        #[case] base: &str,
        #[case] diagnostic: AnalysisProblem,
    ) {
        let mut cache = create_cache_context();
        let analyzed = SemAst::from_ast(
            &parse_statements(sql, Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            composite_domains::context(false).unwrap(),
            &mut cache,
        )
        .unwrap();
        let problems = ::serde_json::to_value(analyzed.context().problems()).unwrap();
        let expected = ::serde_json::to_value(&diagnostic).unwrap();
        assert!(
            problems.as_array().unwrap().contains(&expected),
            "{problems}"
        );
        let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let expression = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        let IndirectionExpr::MemberRef(member) = expression.as_indirection().unwrap() else {
            panic!("member binding")
        };
        assert!(member.member_type().is_none());
        // Conflicting deferred constraints may leave the parameter type unresolved.
        if !sql.contains("$1") {
            assert!(
                member
                    .base()
                    .get_type()
                    .unwrap()
                    .same_catalog_type(&composite_domains::reference(base), analyzed.context(),)
            );
        }
    }
}

impl MemberRef {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.base.walk(visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if self.member_type.is_some()
            && let Some(base) = self.base.get_type()
        {
            if let Some(row) = self.base.as_whole_row()
                && row.is_nominal_relation()
                && let Some(SemScalarExpr::ColumnRef(reference)) = row.field_value(&self.member)
            {
                reference.visit_reference(visitor, ColumnReferenceKind::SelectedRowField)?;
            } else {
                visitor.composite_member(&base, &self.member);
            }
        }
        self.base.visit(visitor)?;
        Ok(())
    }
}

impl MemberRef {
    pub(super) fn row_constructor(&self) -> Option<&RowExpr> {
        self.base
            .row_constructor()?
            .field(&self.member)?
            .row_constructor()
    }

    pub(super) fn set_member_type(&mut self, ty: &Option<TypeReference>) {
        self.member_type.clone_from(ty);
    }

    pub(super) fn collect_constraints(
        &self,
        parameters: &mut ParameterResolution<'_>,
        context: &impl ParseContext,
    ) -> Option<SemScalarExpr> {
        if self.base.is_opaque_record_member(context) {
            return None;
        }
        if let Some(row) = self.base.row_constructor()
            && let Some(field) = row.field(&self.member)
            && field.constraint_node().is_some()
        {
            let mut result = parameters.row_field(field);
            result.retain_indirection(&IndirectionExpr::MemberRef(Box::new(self.clone())));
            return Some(result);
        }
        if self.base.constraint_node().is_none() && !self.base.needs_type_inference() {
            return None;
        }
        let mut result = parameters.member_access(&self.base, &self.member);
        result.retain_indirection(&IndirectionExpr::MemberRef(Box::new(self.clone())));
        Some(result)
    }
}

impl MemberRef {
    pub(super) fn walk_assignment_target<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.base.walk_assignment_target(visitor)?;
        Ok(())
    }
    pub(super) fn visit_assignment_target<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        self.base.visit_assignment_with_column_kind(visitor, kind)?;
        Ok(())
    }
}

crate::sem::definition::definition_struct!(MemberRef {
    plain: [member],
    nested: [base],
    analysis: [member_type, member_not_null],
});
