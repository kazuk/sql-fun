use crate::sem::cast_resolution::CastResolution;
use crate::sem::definition::Catalog;
use crate::{
    ast::{Dialect, Expr},
    names::{FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, InputTypeConstraint, ParseContext, QueryNameResolution,
        ResolvedCast, SemScalarExpr, TypeReference, WildcardQualifiers, WildcardRewriteError,
        parameter_resolution::ParameterResolution,
        scalar_expr::SemScalarExprNode,
        search_path::expand_relation_search_path,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// implicit cast expression
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImplicitCastExpr {
    value: Box<SemScalarExpr>,
    cast_target: TypeReference,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    result_may_be_null: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sequence_reference: Option<FullName>,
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
            sequence_reference: None,
            element_result_may_be_null: None,
        }
    }

    pub(super) fn with_conversion(
        mut self,
        context: &impl ParseContext,
        conversion: Option<&ResolvedCast>,
    ) -> Self {
        self.sequence_reference = bound_sequence(context, &self.cast_target, &self.value);
        if let Some(conversion) = conversion {
            self.set_conversion(context, conversion);
        }
        self
    }

    pub(super) fn set_conversion(
        &mut self,
        context: &impl ParseContext,
        conversion: &ResolvedCast,
    ) {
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sequence_reference: Option<FullName>,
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
            sequence_reference: None,
            element_result_may_be_null: None,
        }
    }

    pub(super) fn with_conversion(
        mut self,
        context: &impl ParseContext,
        conversion: Option<&ResolvedCast>,
    ) -> Self {
        self.sequence_reference = bound_sequence(context, &self.target_type, &self.arg);
        self.set_conversion(context, conversion);
        self
    }

    fn set_conversion(&mut self, context: &impl ParseContext, conversion: Option<&ResolvedCast>) {
        let nullability = ConversionNullability::analyze(context, conversion);
        self.result_may_be_null = nullability.result();
        self.element_result_may_be_null = nullability.element();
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

    pub(super) fn resolved_conversion(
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
    pub(crate) fn rekey_sequence_reference(&mut self, old: &FullName, new: &FullName) {
        if self.sequence_reference.as_ref() == Some(old) {
            self.sequence_reference = Some(new.clone());
        }
    }

    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.arg.walk(visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(sequence) = &self.sequence_reference {
            visitor.schema_sequence(sequence)?;
        }
        self.resolution.visit_type(visitor)?;
        self.arg.visit(visitor)?;
        Ok(())
    }
}

impl ImplicitCastExpr {
    pub(crate) fn rekey_sequence_reference(&mut self, old: &FullName, new: &FullName) {
        if self.sequence_reference.as_ref() == Some(old) {
            self.sequence_reference = Some(new.clone());
        }
    }

    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.value.walk(visitor)?;
        Ok(())
    }
    pub(crate) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(sequence) = &self.sequence_reference {
            visitor.schema_sequence(sequence)?;
        }
        visitor.schema_type(&self.cast_target)?;
        self.value.visit(visitor)?;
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
    use crate::{
        ast::Dialect,
        context::ParseContext,
        names::FullName,
        parse_statements,
        sem::{SemAst, TypeReference},
        test_helpers::{TestParseContext, create_cache_context},
    };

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

fn bound_sequence(
    context: &impl ParseContext,
    target: &TypeReference,
    value: &SemScalarExpr,
) -> Option<FullName> {
    if context.dialect() != Dialect::postgres()
        || !target.same_catalog_type(&TypeReference::from_master_type_name("regclass"), context)
    {
        return None;
    }
    let literal = value.as_const()?.as_string()?;
    let name = FullName::parse_regclass(literal)?;
    expand_relation_search_path(context, &name, |key| {
        context
            .object_kind(key)
            .map(|_| context.get_sequence_impl(key).map(|_| key.clone()))
    })
    .flatten()
}

crate::sem::definition::definition_struct!(TypeCastExpr {
    plain: [],
    nested: [target_type, arg],
    analysis: [
        resolution,
        result_may_be_null,
        sequence_reference,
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
            sequence_reference: _,
            result_may_be_null: _,
            element_result_may_be_null: _,
        } = self;
        value.serialize_definition(serializer, catalog)
    }
}
