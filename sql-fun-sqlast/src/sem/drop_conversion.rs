use crate::{
    ast,
    context::{
        DependentConversion, ParseContext,
        dependency::{DependencyDropAnalysis, DependencyRemovalPlan},
    },
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior,
        OwnershipIdentity, OwnershipLookup, SemAst, SourcePathWithSpan,
        search_path::resolve_conversion,
    },
};

/// The catalog effects of a PostgreSQL DROP CONVERSION statement.
#[derive(Clone, Debug)]
pub struct DropConversion {
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropConversion {
    pub(crate) const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropConversion,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_conversion(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::DropConversion(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropConversion,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let removals = Self::plan_removal(ast, context)?;
        Ok(Self {
            source: context.get_source_path_with_span().cloned(),
            removals,
        })
    }

    fn plan_removal(
        ast: &ast::DropConversion,
        context: &mut impl ParseContext,
    ) -> Result<Option<DependencyRemovalPlan>, AnalysisError> {
        let root = match resolve_conversion(ast.name().parts(), context) {
            Ok(OwnershipLookup::Resolved(OwnershipIdentity::Conversion(id))) => {
                DependentConversion::drop_registration(id)
            }
            Ok(OwnershipLookup::NotFound(_)) if ast.if_exists() => return Ok(None),
            Ok(lookup @ OwnershipLookup::NotFound(_)) => {
                context.report_analysis_problem(AnalysisProblem::ownership_target(
                    lookup.diagnostic(context),
                ))?;
                return Ok(None);
            }
            Err(error) => {
                context.report_analysis_problem(AnalysisProblem::drop_conversion_invalid_name(
                    error.to_string(),
                ))?;
                return Ok(None);
            }
            Ok(_) => {
                return AnalysisError::raise_unexpected_input("DROP CONVERSION lookup outcome");
            }
        };

        match DependencyDropAnalysis::default().resolve_registered_roots(
            context,
            vec![root],
            DropDependencyBehavior::from_ast(&ast.behavior()).is_cascade(),
        )? {
            Ok(plan) => Ok(Some(plan)),
            Err(blocker) => {
                context.report_analysis_problem(AnalysisProblem::drop_conversion_dependency(
                    blocker.removal_name(context),
                ))?;
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::ParseContext,
        names::FullName,
        parse_statements,
        sem::{DropConversion, SemAst},
        test_helpers::{self, create_cache_context, public_analysis_statement},
    };

    #[test]
    fn rejected_drop_produces_no_plan_and_leaves_the_catalog_intact() -> testresult::TestResult {
        let context = test_helpers::apply(
            test_helpers::conversion_context(),
            "CREATE EXTENSION conversion_probe;
             CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;
             ALTER EXTENSION conversion_probe ADD CONVERSION public.member;",
        )?;
        assert_rejected_drop(context)
    }

    fn assert_rejected_drop(mut context: impl ParseContext) -> testresult::TestResult {
        let name = FullName::with_schema("public", "member");
        let definition = context.conversion(&name).unwrap();
        let id = definition.id();
        let key = definition.default_key().unwrap();

        let statement =
            public_analysis_statement("DROP CONVERSION public.member CASCADE", Dialect::postgres());
        let StatementNode::DropConversion(ast) = statement.node() else {
            panic!("expected DROP CONVERSION");
        };
        context.begin_parameter_type_analysis();
        let drop = DropConversion::analyze(ast, &mut context)?;
        let problems = context.analysis_state_mut().take_problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].code(), "drop_conversion_dependency");
        context.finish_analysis(Ok(()))?;
        assert!(drop.removals().is_none());

        let context = context.apply_drop_conversion(&drop)?;
        assert_eq!(context.conversion(&name).map(|item| item.id()), Some(id));
        assert_eq!(context.default_conversion(&key), Some(&name));

        let sql = "ALTER EXTENSION conversion_probe DROP CONVERSION public.member;
                   DROP CONVERSION public.member;
                   CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;";
        let mut cache = create_cache_context();
        let mut context = context;
        for statement in parse_statements(sql, Dialect::postgres()) {
            context = SemAst::from_ast(&statement?, context, &mut cache)?.into_context();
        }
        assert_ne!(context.conversion(&name).unwrap().id(), id);
        assert_eq!(context.default_conversion(&key), Some(&name));
        Ok(())
    }
}
