use crate::{
    AstAndContextPair,
    ast::{self, ObjectKind},
    context::{
        ParseContext, SchemaFileContext,
        dependency::{DependencyDropAnalysis, DependencyRemovalPlan, DependencyRemovalSource},
    },
    sem::{
        AnalysisError, AnalysisProblem, DropDependencyBehavior, OwnershipIdentity, OwnershipLookup,
        SemAst, SourcePathWithSpan, ownership::RequestedIdentity,
    },
};

/// A procedure drop with its complete binding history and validated removal plan.
#[derive(Clone, Debug)]
pub struct DropProcedure {
    lookups: Vec<OwnershipLookup>,
    targets: Vec<OwnershipIdentity>,
    if_exists: bool,
    cascade: bool,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropProcedure {
    fn new(ast: &ast::DropProcedure, context: &impl ParseContext) -> Self {
        Self {
            lookups: Vec::new(),
            targets: Vec::new(),
            if_exists: ast.if_exists(),
            cascade: DropDependencyBehavior::from_ast(&ast.behavior()).is_cascade(),
            source: context.get_source_path_with_span().cloned(),
            removals: None,
        }
    }

    /// One outcome per input target, including duplicates and skipped misses.
    pub fn lookups(&self) -> &[OwnershipLookup] {
        &self.lookups
    }

    /// Distinct successfully bound procedures, even if another target failed.
    pub fn targets(&self) -> &[OwnershipIdentity] {
        &self.targets
    }

    /// Whether missing targets are skipped.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// Whether dependent removals were requested.
    pub const fn cascade(&self) -> bool {
        self.cascade
    }

    /// Location of the statement, when available.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    /// Whether a nonempty removal plan passed validation.
    pub const fn applicable(&self) -> bool {
        self.removals.is_some()
    }

    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }

    pub(crate) const fn removal_source(&self) -> DependencyRemovalSource<'_> {
        DependencyRemovalSource::from_procedure_drop(self.source())
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropProcedure,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_procedure(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_procedure(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropProcedure,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self::new(ast, context);
        let mut valid = true;
        for target in ast.targets() {
            let request =
                RequestedIdentity::from_ast_object_target(target, ObjectKind::PROCEDURE, context)?;
            let lookup = request.resolve_procedure(target, context);
            if let Some(identity) = lookup.identity() {
                if !statement.targets.contains(identity) {
                    statement.targets.push(identity.clone());
                }
            } else if !(statement.if_exists && lookup.is_missing()) {
                valid = false;
                context.report_analysis_problem(AnalysisProblem::ownership_target(
                    lookup.diagnostic(context),
                ))?;
            }
            statement.lookups.push(lookup);
        }
        if valid && !statement.targets.is_empty() {
            statement.plan_removal(context)?;
        }
        Ok(statement)
    }

    fn plan_removal(&mut self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        let roots = self
            .targets
            .iter()
            .map(SchemaFileContext::procedure_removal)
            .collect();
        if let Ok(plan) = DependencyDropAnalysis::default().resolve_registered_roots(
            context,
            roots,
            self.cascade,
        )? && plan
            .blocking_removal(context, self.removal_source())?
            .is_none()
        {
            self.removals = Some(plan);
            return Ok(());
        }
        context.report_analysis_problem(AnalysisProblem::drop_procedure_dependency())
    }
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::ownership::{apply_ownership_sql, ownership_context};

    #[test]
    fn preserves_ordered_bindings_even_when_removal_is_rejected() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE PROCEDURE public.p(integer) LANGUAGE sql AS 'SELECT 1'",
            "CREATE PROCEDURE public.p(text) LANGUAGE sql AS 'SELECT 1'",
            "CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let result = apply_ownership_sql(
            context,
            "DROP PROCEDURE IF EXISTS public.p(integer), public.absent, public.p, public.f(integer), public.p(missing_type), public.p(integer)",
        )?;
        let drop = result.ast().as_drop_procedure().unwrap();
        assert!(!drop.applicable());
        assert!(drop.if_exists());
        assert_eq!(drop.targets().len(), 1);
        let codes: Vec<_> = drop.lookups().iter().map(|lookup| lookup.code()).collect();
        assert_eq!(
            codes,
            [
                "resolved",
                "ownership_target_not_found",
                "ownership_target_ambiguous",
                "ownership_invalid_target_kind",
                "ownership_argument_type_not_found",
                "resolved"
            ]
        );
        let retry = apply_ownership_sql(
            result.into_context(),
            "DROP PROCEDURE IF EXISTS public.absent, public.p(integer)",
        )?;
        let drop = retry.ast().as_drop_procedure().unwrap();
        assert!(drop.applicable());
        assert_eq!(drop.lookups().len(), 2);
        assert!(drop.lookups()[0].is_missing());
        assert_eq!(drop.lookups()[1].identity(), drop.targets().first());
        Ok(())
    }
}
