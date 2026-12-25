mod oid_alias;

use std::{hash::Hash, sync::Arc};

use self::oid_alias::OidAliasBinding;
use crate::{
    ast::{Dialect, Expr},
    names::TableName,
    sem::{
        AnalysisError, AnalysisProblem, InputTypeConstraint, OwnershipIdentity, ParseContext,
        QueryNameResolution, ResolvedCast, SemScalarExpr, SemanticVisitor, SemanticVisitorMut,
        SequenceId, TypeReference, WildcardQualifiers, WildcardRewriteError,
        cast_resolution::CastResolution, definition::Catalog,
        parameter_resolution::ParameterResolution, scalar_expr::SemScalarExprNode,
    },
};

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
enum ConversionRoutine {
    #[default]
    Pending,
    Selected(Option<Arc<OwnershipIdentity>>),
}

// Dependency traversal retains this metadata independently of expression structure.
#[derive(Clone, Debug, Default, Eq)]
pub(super) struct ConversionRoutineMetadata(ConversionRoutine);

impl PartialEq for ConversionRoutineMetadata {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Hash for ConversionRoutineMetadata {
    fn hash<H: std::hash::Hasher>(&self, _state: &mut H) {}
}

impl ConversionRoutine {
    fn retain(&mut self, conversion: Option<&ResolvedCast>) {
        if let Self::Pending = self
            && let Some(conversion) = conversion
        {
            *self = Self::Selected(conversion.schema_function().cloned());
        }
    }
}

impl ConversionRoutineMetadata {
    pub(super) fn retain(&mut self, conversion: Option<&ResolvedCast>) {
        self.0.retain(conversion);
    }

    pub(super) fn visit(&self, visitor: &mut impl SemanticVisitor) -> Result<(), AnalysisError> {
        if let ConversionRoutine::Selected(Some(identity)) = &self.0 {
            visitor.schema_routine(identity)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_conversion_routine_state {
    use crate::{
        sem::{
            CastContext, PgBuiltInType, ResolvedCast, scalar_expr::cast_expr::ConversionRoutine,
        },
        test_helpers::function_cast,
    };
    use std::collections::HashSet;

    #[test]
    fn distinguishes_pending_absent_and_selected_routines() {
        let mut first = ConversionRoutine::default();
        let mut second = ConversionRoutine::default();
        for (binding, source) in [
            (&mut first, PgBuiltInType::int4()),
            (&mut second, PgBuiltInType::int8()),
        ] {
            let cast = ResolvedCast::direct(&function_cast(&source, CastContext::explicit()));
            binding.retain(Some(&cast));
        }
        let states = HashSet::from([
            ConversionRoutine::Pending,
            ConversionRoutine::Selected(None),
            first.clone(),
            second,
        ]);
        assert_eq!(states.len(), 4);
        assert!(states.contains(&first));
    }
}

/// implicit cast expression
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImplicitCastExpr {
    value: Box<SemScalarExpr>,
    cast_target: TypeReference,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    result_may_be_null: bool,
    #[serde(skip)]
    oid_alias: OidAliasBinding,
    #[serde(skip)]
    conversion_routine: ConversionRoutineMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    element_result_may_be_null: Option<bool>,
}

impl ImplicitCastExpr {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.cast_target.rename_relation(old, new);
    }

    pub(crate) fn projection_operand(&self) -> (&SemScalarExpr, &TypeReference) {
        (&self.value, &self.cast_target)
    }

    /// create a implicit cast expression
    #[must_use]
    pub fn new(value: &SemScalarExpr, cast_target: &TypeReference) -> Self {
        Self {
            value: Box::new(value.clone()),
            cast_target: cast_target.clone(),
            result_may_be_null: false,
            oid_alias: OidAliasBinding::default(),
            conversion_routine: ConversionRoutineMetadata::default(),
            element_result_may_be_null: None,
        }
    }

    pub(super) fn with_conversion(
        mut self,
        context: &mut impl ParseContext,
        conversion: Option<&ResolvedCast>,
    ) -> Result<Self, AnalysisError> {
        self.bind_oid_alias(context)?;
        if let Some(conversion) = conversion {
            self.set_conversion(context, conversion);
        }
        Ok(self)
    }

    pub(super) fn bind_oid_alias(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self.oid_alias == OidAliasBinding::NotApplicable {
            self.oid_alias = OidAliasBinding::analyze(context, &self.cast_target, &self.value)?;
        }
        Ok(())
    }

    pub(super) fn set_conversion(
        &mut self,
        context: &impl ParseContext,
        conversion: &ResolvedCast,
    ) {
        self.conversion_routine.retain(Some(conversion));
        let nullability = ConversionNullability::analyze(context, Some(conversion));
        self.result_may_be_null = nullability.result();
        self.element_result_may_be_null = nullability.element();
    }

    #[cfg(test)]
    pub(crate) const fn element_result_may_be_null(&self) -> Option<bool> {
        self.element_result_may_be_null
    }
}

impl SemScalarExprNode for ImplicitCastExpr {
    fn get_type(&self) -> Option<TypeReference> {
        Some(self.cast_target.clone())
    }

    fn is_not_null(&self) -> Option<bool> {
        cast_nullability(self.result_may_be_null, &self.value)
    }
}

/// explicit cast expression
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TypeCastExpr {
    target_type: TypeReference,
    resolution: QueryNameResolution,
    arg: Box<SemScalarExpr>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    result_may_be_null: bool,
    #[serde(skip)]
    oid_alias: OidAliasBinding,
    #[serde(skip)]
    conversion_routine: ConversionRoutineMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    element_result_may_be_null: Option<bool>,
}

impl TypeCastExpr {
    // Keep the possible top-level call depth and whether identity is still pending.
    pub(super) fn table_root_depth(&self) -> (usize, bool) {
        let (depth, pending) = self.arg.table_root_depth();
        if depth == 0 {
            return (0, false);
        }
        let Some(source) = self.arg.placement_result_type() else {
            return (depth + 1, true);
        };
        if source == self.target_type {
            (depth + 1, pending)
        } else {
            (0, false)
        }
    }
}

impl TypeCastExpr {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.target_type.rename_relation(old, new);
        self.resolution.rename_relation(old, new);
    }

    pub(crate) fn projection_operand(&self) -> (&SemScalarExpr, &TypeReference) {
        (&self.arg, &self.target_type)
    }

    pub(super) fn record_operand(&self) -> Option<&SemScalarExpr> {
        if self.target_type == TypeReference::from_master_type_name("record") {
            Some(&self.arg)
        } else {
            None
        }
    }

    pub(super) fn constructor_projection_name(&self) -> Option<&'static str> {
        self.arg.constructor_projection_name()
    }

    pub(super) fn grouping_key_operand(&self) -> Option<&SemScalarExpr> {
        if self.resolution.is_resolved() && self.arg.get_type().as_ref() == Some(&self.target_type)
        {
            Some(&self.arg)
        } else {
            None
        }
    }

    /// Analyzed operand of this explicit cast.
    pub fn argument(&self) -> &SemScalarExpr {
        &self.arg
    }

    /// Completed target-name resolution (or SQLite affinity interpretation).
    pub const fn resolution(&self) -> &QueryNameResolution {
        &self.resolution
    }

    pub(super) fn from_resolved(target_type: &TypeReference, arg: &SemScalarExpr) -> Self {
        Self {
            target_type: target_type.clone(),
            resolution: QueryNameResolution::type_reference(target_type),
            arg: Box::new(arg.clone()),
            result_may_be_null: false,
            oid_alias: OidAliasBinding::default(),
            conversion_routine: ConversionRoutineMetadata::default(),
            element_result_may_be_null: None,
        }
    }

    pub(super) fn with_conversion(
        mut self,
        context: &mut impl ParseContext,
        conversion: Option<&ResolvedCast>,
    ) -> Result<Self, AnalysisError> {
        self.oid_alias = OidAliasBinding::analyze(context, &self.target_type, &self.arg)?;
        self.set_conversion(context, conversion);
        Ok(self)
    }

    fn set_conversion(&mut self, context: &impl ParseContext, conversion: Option<&ResolvedCast>) {
        self.conversion_routine.retain(conversion);
        let nullability = ConversionNullability::analyze(context, conversion);
        self.result_may_be_null = nullability.result();
        self.element_result_may_be_null = nullability.element();
    }

    pub(super) fn with_conversion_routine(mut self, conversion: Option<&ResolvedCast>) -> Self {
        self.conversion_routine.retain(conversion);
        self
    }

    pub(super) const fn conversion_routine(&self) -> &ConversionRoutineMetadata {
        &self.conversion_routine
    }

    pub(super) fn analyze_conversion(
        context: &mut impl ParseContext,
        source: &TypeReference,
        target: &TypeReference,
        arg: &mut SemScalarExpr,
    ) -> Result<Option<ResolvedCast>, AnalysisError> {
        let source = Self::canonical_source(context, source);
        if arg.coerce_row_cast(context, target) {
            return Ok(None);
        }
        let conversion = context.get_explicit_cast(&source, target);
        if conversion.is_none() {
            context.report_analysis_problem(AnalysisProblem::explicit_cast_not_defined(
                source.diagnostic_type(context),
                target.diagnostic_type(context),
            ))?;
        }
        Ok(conversion)
    }

    pub(super) fn refresh_conversion(&mut self, context: &impl ParseContext) {
        let conversion = Self::resolved_conversion(context, &self.arg, &self.target_type);
        self.set_conversion(context, conversion.as_ref());
    }

    pub(crate) fn resolved_conversion(
        context: &impl ParseContext,
        arg: &SemScalarExpr,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        if context.dialect() != Dialect::postgres() {
            return None;
        }
        let source = arg.get_type()?;
        context.get_explicit_cast(&Self::canonical_source(context, &source), target)
    }

    fn canonical_source(context: &impl ParseContext, source: &TypeReference) -> TypeReference {
        if source.is_dynamic() {
            return source.clone();
        }
        // Stored declarations may retain unqualified names.
        context
            .canonicalize_type_ref(source)
            .unwrap_or_else(|| source.clone())
    }

    pub(super) fn with_resolution(mut self, resolution: QueryNameResolution) -> Self {
        self.resolution = resolution;
        self
    }
}

impl SemScalarExprNode for TypeCastExpr {
    fn get_type(&self) -> Option<TypeReference> {
        Some(self.target_type.clone())
    }

    fn is_not_null(&self) -> Option<bool> {
        cast_nullability(self.result_may_be_null, &self.arg)
    }
}

pub(super) struct ConversionNullability {
    result: bool,
    element: Option<bool>,
}

impl ConversionNullability {
    pub(super) const fn result(&self) -> bool {
        self.result
    }

    pub(super) const fn element(&self) -> Option<bool> {
        self.element
    }

    pub(super) fn analyze(context: &impl ParseContext, conversion: Option<&ResolvedCast>) -> Self {
        Self {
            result: conversion.is_some_and(|cast| cast.may_return_null_for_non_null_input(context)),
            element: match conversion {
                Some(cast) => cast
                    .element_conversion()
                    .map(|element| element.may_return_null_for_non_null_input(context)),
                None => None,
            },
        }
    }
}

fn cast_nullability(result_may_be_null: bool, operand: &SemScalarExpr) -> Option<bool> {
    if result_may_be_null {
        Some(false)
    } else {
        operand.is_not_null()
    }
}

impl TypeCastExpr {
    pub(super) fn invalid_oid_alias(&self) -> bool {
        self.oid_alias == OidAliasBinding::InvalidLiteral
    }

    pub(crate) fn bind_sequence(&mut self, id: SequenceId) {
        self.oid_alias = OidAliasBinding::sequence(id);
    }

    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.arg.walk(visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.oid_alias.visit(visitor)?;
        self.conversion_routine.visit(visitor)?;
        self.resolution.visit_type(visitor)?;
        self.arg.visit(visitor)?;
        Ok(())
    }
}

impl ImplicitCastExpr {
    pub(super) fn invalid_oid_alias(&self) -> bool {
        self.oid_alias == OidAliasBinding::InvalidLiteral
    }

    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.value.walk(visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        self.oid_alias.visit(visitor)?;
        self.conversion_routine.visit(visitor)?;
        visitor.schema_type(&self.cast_target)?;
        self.value.visit(visitor)?;
        Ok(())
    }
}

// Covers semantic traversal of stored bindings through independent catalog changes.
#[cfg(test)]
mod test_conversion_routine_references {
    use crate::{
        context::ParseContext,
        names::FullName,
        sem::{OwnershipIdentity, TypeReference},
        test_helpers,
        test_helpers::{RoutineReferences, apply_ownership_sql},
    };

    #[test]
    fn conversion_binding_preserves_cast_serialization_and_structural_hash()
    -> testresult::TestResult {
        use crate::{
            sem::{
                CastContext, PgBuiltInType, ResolvedCast, ScalarConstExpr, SemScalarExpr,
                scalar_expr::{ImplicitCastExpr, TypeCastExpr},
            },
            test_helpers::{TestParseContext, assert_same_cast_structure, function_cast},
        };

        let mut context = TestParseContext::default();
        let source = PgBuiltInType::int4();
        let target = PgBuiltInType::text();
        let conversion = ResolvedCast::direct(&function_cast(&source, CastContext::explicit()));
        let operand = SemScalarExpr::Const(ScalarConstExpr::new_integer(1));
        let bound = TypeCastExpr::from_resolved(&target, &operand)
            .with_conversion(&mut context, Some(&conversion))?;
        let mut without_binding = bound.clone();
        without_binding.conversion_routine = Default::default();

        assert_same_cast_structure(&bound, &without_binding)?;

        let implicit = ImplicitCastExpr::new(&operand, &target)
            .with_conversion(&mut context, Some(&conversion))?;
        let mut implicit_without_binding = implicit.clone();
        implicit_without_binding.conversion_routine = Default::default();
        assert_same_cast_structure(&implicit, &implicit_without_binding)?;

        let mut references = RoutineReferences::default();
        bound.visit(&mut references)?;
        assert_eq!(references.routines().len(), 1);
        Ok(())
    }

    #[test]
    fn traversal_reports_the_operation_applied_to_the_operand() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TYPE a AS ENUM ('x');
             CREATE TYPE b AS ENUM ('x');
             CREATE TYPE c AS ENUM ('x');
             CREATE TYPE row_b AS (x b);
             CREATE FUNCTION convert(a) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE FUNCTION convert_array(a[]) RETURNS b[] LANGUAGE sql AS 'SELECT NULL';
             CREATE CAST (a AS b) WITH FUNCTION convert(a) AS ASSIGNMENT;
             CREATE CAST (a[] AS b[]) WITH FUNCTION convert_array(a[]);
             CREATE CAST (a AS c) WITH INOUT;
             CREATE TABLE inputs (x a, xs a[]);
             CREATE TABLE outputs (y b);",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let result = apply_ownership_sql(
            context,
            "SELECT xs::b[], ARRAY[x]::b[], ROW(x)::row_b, x::c, x::a FROM inputs",
        )?;
        assert!(
            result.context().problems().is_empty(),
            "{:?}",
            result.context().problems()
        );
        let mut references = RoutineReferences::default();
        result.ast().visit_references(&mut references)?;
        let names: Vec<_> = references
            .routines()
            .iter()
            .map(OwnershipIdentity::routine_name)
            .collect();
        assert_eq!(
            names,
            [
                &FullName::with_schema("public", "convert_array"),
                &FullName::with_schema("public", "convert"),
                &FullName::with_schema("public", "convert"),
            ],
        );

        let assignment = apply_ownership_sql(
            result.into_context(),
            "INSERT INTO outputs SELECT x FROM inputs",
        )?;
        assert!(
            assignment.context().problems().is_empty(),
            "{:?}",
            assignment.context().problems()
        );
        let mut references = RoutineReferences::default();
        assignment.ast().visit_references(&mut references)?;
        assert_eq!(references.routines().len(), 1);
        assert_eq!(
            references.routines()[0].routine_name(),
            &FullName::with_schema("public", "convert")
        );
        Ok(())
    }

    #[test]
    fn json_value_default_exposes_its_conversion() -> testresult::TestResult {
        use crate::test_helpers::heavy;

        let context = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE TYPE public.a AS ENUM ('x');
             CREATE TYPE public.b AS ENUM ('x');
             CREATE FUNCTION public.convert(public.a) RETURNS public.b LANGUAGE sql AS 'SELECT NULL';
             CREATE CAST (public.a AS public.b) WITH FUNCTION public.convert(public.a);",
        )?;
        let result = apply_ownership_sql(
            context,
            "SELECT JSON_VALUE('{}'::jsonb, '$.x' RETURNING public.b
                               DEFAULT 'x'::public.a ON EMPTY)",
        )?;
        assert!(
            result.context().problems().is_empty(),
            "{:?}",
            result.context().problems()
        );
        let mut references = RoutineReferences::default();
        result.ast().visit_references(&mut references)?;
        assert_eq!(references.routines().len(), 1);
        assert_eq!(
            references.routines()[0].routine_name(),
            &FullName::with_schema("public", "convert")
        );
        Ok(())
    }

    #[test]
    fn original_conversion_survives_cast_recreation() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE a AS ENUM ('x');
             CREATE TYPE b AS ENUM ('x');
             CREATE DOMAIN da AS a;
             CREATE DOMAIN db AS b;
             CREATE FUNCTION convert(a) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE FUNCTION convert(integer) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE FUNCTION replacement(a) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE FUNCTION accepts(b) RETURNS integer LANGUAGE sql AS 'SELECT 1';
             CREATE FUNCTION requires_a(a) RETURNS integer LANGUAGE sql AS 'SELECT 1';
             CREATE CAST (a AS b) WITH FUNCTION convert(a) AS IMPLICIT;
             CREATE TABLE inputs (x a, xs a[], dx da);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let sql = "SELECT x::b, accepts(x), xs::b[], dx::db, COALESCE($1, x)::b,
                          requires_a($1) FROM inputs";
        let original =
            apply_ownership_sql(test_helpers::schema_creation_child(parent.clone()), sql)?;
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent),
            "DROP CAST (a AS b);
             CREATE CAST (a AS b) WITH FUNCTION replacement(a) AS IMPLICIT;",
        )?;
        let new = apply_ownership_sql(child, sql)?;

        for (result, name) in [(&original, "convert"), (&new, "replacement")] {
            assert!(
                result.context().problems().is_empty(),
                "{:?}",
                result.context().problems()
            );
            let mut references = RoutineReferences::default();
            result.ast().visit_references(&mut references)?;
            assert_eq!(
                references.routines().len(),
                5,
                "{:?}",
                references.routines()
            );
            for identity in references.routines() {
                assert_eq!(
                    identity.routine_name(),
                    &FullName::with_schema("public", name)
                );
                let arguments = identity.arguments().expect("exact signature");
                assert_eq!(arguments.len(), 1);
                let argument = arguments[0].as_ref().expect("resolved argument");
                let source =
                    TypeReference::concrete_type_ref(&FullName::with_schema("public", "a"), false);
                assert!(argument.same_catalog_type(&source, result.context()));
            }
        }
        Ok(())
    }
}

impl TypeCastExpr {
    pub(crate) fn collect_constraints(
        &mut self,
        parameters: &mut ParameterResolution<'_>,
        context: &mut impl ParseContext,
    ) -> Result<Option<SemScalarExpr>, AnalysisError> {
        if self.arg.constraint_node().is_none() {
            return Ok(None);
        }
        let target = if context.dialect() == Dialect::postgres() {
            if let Some(target) = context.canonicalize_type_ref(&self.target_type) {
                parameters.require(context, &self.arg, &target, true);
                target
            } else {
                self.target_type.clone()
            }
        } else {
            self.target_type.clone()
        };
        Ok(Some(parameters.operation(
            "CAST",
            std::slice::from_ref(&self.arg),
            &InputTypeConstraint::exact(&target),
            None,
        )))
    }
}

#[cfg(test)]
mod test_sqlite_casts_do_not_require_postgres_casts {
    #[cfg(feature = "sqlite")]
    use crate::ast::Dialect;
    #[cfg(feature = "sqlite")]
    use crate::context::ParseContext;
    #[cfg(feature = "sqlite")]
    use crate::names::FullName;
    #[cfg(feature = "sqlite")]
    use crate::parse_statements;
    #[cfg(feature = "sqlite")]
    use crate::sem::SemAst;
    #[cfg(feature = "sqlite")]
    use crate::sem::TypeReference;
    #[cfg(feature = "sqlite")]
    use crate::test_helpers::TestParseContext;
    #[cfg(feature = "sqlite")]
    use crate::test_helpers::create_cache_context;

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    #[case::projection("select cast(?1 as integer) as n")]
    #[case::cte("with x as (select cast(?1 as integer) as n) select n from x")]
    fn sqlite_casts_do_not_require_postgres_casts(#[case] sql: &str) {
        let mut cache_context = create_cache_context();
        let mut context = TestParseContext::default().with_dialect(Dialect::sqlite());
        context.setup_type(TypeReference::from_full_name(FullName::from_local_name(
            "integer",
        )));
        let result = SemAst::from_ast(
            &parse_statements(sql, Dialect::sqlite())
                .next()
                .unwrap()
                .unwrap(),
            context,
            &mut cache_context,
        )
        .unwrap();
        assert!(
            result
                .context()
                .parameter_constraints()
                .parameter(1)
                .unwrap()
                .constraint()
                .is_any()
        );
        assert_eq!(result.context().reported_problem_count(), 0);
        let select = result.ast().clone().into_select_statemtnt().unwrap();
        assert!(
            select
                .result_columns()
                .get_column_at(0)
                .unwrap()
                .col_type()
                .is_some()
        );
    }
}

impl ImplicitCastExpr {
    pub(crate) fn projection_expression(
        &self,
        bindings: &WildcardQualifiers,
        context: &impl ParseContext,
    ) -> Result<Expr, WildcardRewriteError> {
        let (argument, target) = self.projection_operand();
        argument.projection_cast(target, bindings, context)
    }
}

impl TypeCastExpr {
    pub(crate) fn projection_expression(
        &self,
        bindings: &WildcardQualifiers,
        context: &impl ParseContext,
    ) -> Result<Expr, WildcardRewriteError> {
        let (argument, target) = self.projection_operand();
        argument.projection_cast(target, bindings, context)
    }
}

crate::sem::definition::definition_struct!(TypeCastExpr {
    plain: [],
    nested: [target_type, arg],
    analysis: [
        resolution,
        result_may_be_null,
        oid_alias,
        conversion_routine,
        element_result_may_be_null
    ],
});

impl crate::sem::definition::Definition for ImplicitCastExpr {
    fn serialize_definition<S: ::serde::Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        let Self {
            value,
            cast_target: _,
            oid_alias: _,
            conversion_routine: _,
            result_may_be_null: _,
            element_result_may_be_null: _,
        } = self;
        value.serialize_definition(serializer, catalog)
    }
}
