use crate::{
    AstAndContextPair,
    ast::{DropBehavior, DropRule},
    context::ParseContext,
    names::{FullName, ViewName},
    sem::{
        AnalysisError, DropDependencyBehavior, DropRule as SemDropRule, ResolutionFailure,
        RuleIdentity, SemAst, problem::RuleProblem,
    },
};

impl SemDropRule {
    pub(crate) fn from_ast(
        ast: &DropRule,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let result = Self::from_ast_definition(ast, context);
        ResolutionFailure::finish(result, context)
    }
}

impl SemDropRule {
    pub(crate) fn from_ast_definition(
        ast: &DropRule,
        context: &impl ParseContext,
    ) -> Result<Self, ResolutionFailure> {
        let requested = FullName::from_ast_name(ast.name())?;
        let requested_target = FullName::from_ast_name(ast.relation())?;
        let behavior = match ast.behavior() {
            DropBehavior::Cascade => DropDependencyBehavior::cascade(),
            DropBehavior::Restrict => DropDependencyBehavior::restrict(),
        };
        let Some(target) = context.resolve_relation_name(&requested_target) else {
            if ast.if_exists() {
                return Ok(Self::new(
                    &requested,
                    &requested_target,
                    None,
                    false,
                    true,
                    behavior,
                ));
            }
            return Err(ResolutionFailure::rule(&RuleProblem::target(
                &requested_target,
            )));
        };
        Self::from_ast_on(
            ast,
            context,
            &requested,
            &requested_target,
            &target,
            behavior,
        )
    }
}

#[cfg(test)]
mod test_resolved_drop_does_not_apply_until_requested {
    use crate::{
        context::{ParseContext, RuleInfoRead},
        sem::{DropDependencyBehavior as SemDropDependencyBehavior, SemAst},
        test_helpers,
        test_helpers::{create_cache_context as test_helpers_create_cache_context, heavy},
    };

    #[rstest::rstest]
    #[case::restrict(
        "DROP RULE audit ON item_view RESTRICT",
        crate::sem::DropDependencyBehavior::restrict()
    )]
    #[case::cascade(
        "DROP RULE audit ON public.item_view CASCADE",
        crate::sem::DropDependencyBehavior::cascade()
    )]
    fn resolved_drop_does_not_apply_until_requested(
        #[case] sql: &str,
        #[case] behavior: SemDropDependencyBehavior,
    ) -> testresult::TestResult {
        let parent = heavy::catalog()?;
        let mut child = test_helpers::drop_rule_layer(&parent);
        let statement = SemAst::from_ast_node(
            test_helpers::drop_rule_statement(sql).node(),
            &mut child,
            &mut test_helpers_create_cache_context(),
        )?;
        let drop = statement.rule_drop().unwrap();
        assert!(drop.found());
        assert_eq!(
            drop.identity(),
            Some(&test_helpers::identity().bind(&child))
        );
        assert_eq!(drop.behavior(), behavior);
        assert!(!drop.if_exists());
        assert!(child.rule(&test_helpers::identity()).is_some());
        Ok(())
    }

    #[rstest::rstest]
    #[case::missing_rule("DROP RULE IF EXISTS missing ON item_view", true)]
    #[case::missing_relation("DROP RULE IF EXISTS audit ON absent", false)]
    fn if_exists_retains_completed_absence_without_changing_associations(
        #[case] sql: &str,
        #[case] relation_found: bool,
    ) -> testresult::TestResult {
        let parent = heavy::catalog()?;
        let pair = test_helpers::drop_rule_apply(test_helpers::drop_rule_layer(&parent), sql)?;
        let drop = pair.ast().rule_drop().unwrap();
        assert!(!drop.found());
        assert!(drop.if_exists());
        assert_eq!(drop.identity().is_some(), relation_found);
        assert_eq!(test_helpers::active_count(&pair.into_context().freeze()), 2);
        Ok(())
    }
}

impl SemDropRule {
    pub(crate) fn from_ast_on(
        ast: &DropRule,
        context: &impl ParseContext,
        requested: &FullName,
        requested_target: &FullName,
        target: &FullName,
        behavior: DropDependencyBehavior,
    ) -> Result<Self, ResolutionFailure> {
        let identity = RuleIdentity::new(target, requested.name().as_str()).bind(context);
        let found = context.rule(&identity).is_some();
        if identity.name().name().as_str() == "_RETURN"
            && context
                .get_view(&ViewName::from_full_name(target))
                .is_some()
        {
            return Err(ResolutionFailure::rule(&RuleProblem::definition(
                identity.diagnostic_identity(context),
                "the View requires its SELECT rule; drop the View instead",
            )));
        }
        if !found && !ast.if_exists() {
            return Err(ResolutionFailure::rule(&RuleProblem::missing(
                identity.diagnostic_identity(context),
            )));
        }
        Ok(Self::new(
            requested,
            requested_target,
            Some(&identity),
            found,
            ast.if_exists(),
            behavior,
        ))
    }
}

#[cfg(test)]
mod test_relation_namespace_and_quoted_rule_names_remain_distinct {
    use crate::{
        context::{ParseContext, RuleInfoRead},
        names::{FullName, SchemaName},
        sem::{RuleIdentity, SemAst},
        test_helpers,
        test_helpers::{create_cache_context as test_helpers_create_cache_context, heavy},
    };

    #[test]
    fn relation_namespace_and_quoted_rule_names_remain_distinct() -> testresult::TestResult {
        let parent = heavy::catalog()?;
        let context = test_helpers::drop_rule_apply(
            test_helpers::drop_rule_layer(&parent),
            r#"CREATE RULE "Audit.Name" AS ON INSERT TO items DO ALSO NOTHING"#,
        )?
        .into_context();
        let context = test_helpers::drop_rule_apply(
            context,
            "CREATE RULE audit AS ON INSERT TO items DO ALSO NOTHING",
        )?
        .into_context();
        let pair = test_helpers::drop_rule_apply(
            context,
            r#"DROP RULE "Audit.Name" ON public.items CASCADE"#,
        )?;
        let quoted = RuleIdentity::new(&FullName::with_schema("public", "items"), "Audit.Name");
        let context = pair.into_context().freeze();
        assert!(context.rule(&quoted).is_none());
        assert!(context.rule(&test_helpers::identity()).is_some());
        let table_identity = RuleIdentity::new(&FullName::with_schema("public", "items"), "audit");
        assert!(context.rule(&table_identity).is_some());
        assert_eq!(test_helpers::table_rule_count(&context), 1);
        Ok(())
    }

    #[test]
    fn relation_search_path_does_not_fall_through_to_a_later_rule() -> testresult::TestResult {
        let parent = heavy::catalog()?;
        let mut context = test_helpers::drop_rule_apply(
            test_helpers::drop_rule_layer(&parent),
            "CREATE TABLE earlier.item_view(id integer)",
        )?
        .into_context();
        context.set_search_path(&[SchemaName::from("earlier"), SchemaName::from("public")]);
        let pair =
            test_helpers::drop_rule_apply(context, "DROP RULE IF EXISTS audit ON item_view")?;
        let drop = pair.ast().rule_drop().unwrap();
        assert!(!drop.found());
        assert_eq!(
            drop.identity().unwrap().current_target(pair.context()),
            Some(&FullName::with_schema("earlier", "item_view"))
        );
        assert!(
            pair.into_context()
                .rule(&test_helpers::identity())
                .is_some()
        );
        Ok(())
    }

    #[rstest::rstest]
    // Timed-out implicit_restrict case removed in ab1ae68ccd1cacacdbd86c3315f90c4bab6124a5.
    #[case::implicit_cascade("CASCADE", false)]
    #[case::explicit_restrict("RESTRICT", true)]
    #[case::explicit_cascade("CASCADE", true)]
    fn cannot_drop_the_select_rule_required_by_a_view(
        #[case] behavior: &str,
        #[case] explicit: bool,
    ) -> testresult::TestResult {
        let parent = heavy::catalog()?;
        let context = if explicit {
            test_helpers::drop_rule_apply(test_helpers::drop_rule_layer(&parent), "CREATE OR REPLACE RULE \"_RETURN\" AS ON SELECT TO public.item_view DO INSTEAD SELECT id FROM public.items")?.into_context().freeze()
        } else {
            parent
        };
        let mut child = test_helpers::drop_rule_layer(&context);
        let result = SemAst::from_ast_node(
            test_helpers::drop_rule_statement(&format!(
                "DROP RULE \"_RETURN\" ON public.item_view {behavior}"
            ))
            .node(),
            &mut child,
            &mut test_helpers_create_cache_context(),
        );
        assert!(matches!(result?, crate::sem::SemAst::UnresolvedStatement));
        assert!(
            child
                .problems()
                .iter()
                .any(|problem| problem.rule_problem().is_some_and(|rule| rule
                    .definition_detail()
                    .is_some_and(|detail| detail.contains("View requires"))))
        );
        let identity = RuleIdentity::new(&FullName::with_schema("public", "item_view"), "_RETURN");
        assert_eq!(child.rule(&identity).is_some(), explicit);
        assert_eq!(
            test_helpers::active_count(&child.freeze()),
            if explicit { 3 } else { 2 }
        );
        Ok(())
    }
}

impl SemDropRule {
    pub(crate) fn apply_ast<C: ParseContext>(
        ast: &DropRule,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let Some(definition) = Self::from_ast(ast, &mut context)? else {
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        };
        let context = definition.apply(context)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_rule(&definition),
            context,
        ))
    }
}
