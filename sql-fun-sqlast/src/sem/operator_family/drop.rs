//! Standalone removal of a method-qualified PostgreSQL operator family.
use crate::{
    ast::{DropBehavior, operator_family::DropOperatorFamily as Syntax},
    context::{
        ParseContext,
        dependency::{
            DependencyDropAnalysis, DependencyRegistration, DependencyRemovalPlan,
            DependencyRemovalSource,
        },
    },
    names::FullName,
    sem::{
        AnalysisError, AstAndContextPair, DropDependencyBehavior, SemAst, SourcePathWithSpan,
        operator_family::{OperatorFamilyKey, report_family_problem, require_index_method},
    },
};

/// Resolved target and preflighted catalog effects of DROP OPERATOR FAMILY.
#[derive(Clone, Debug)]
pub struct DropOperatorFamily {
    target: Option<OperatorFamilyKey>,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
    skipped: bool,
}
impl DropOperatorFamily {
    /// Exact family found during analysis, including a blocked target.
    pub const fn target(&self) -> Option<&OperatorFamilyKey> {
        self.target.as_ref()
    }
    /// Whether the statement can apply, including an IF EXISTS no-op.
    pub const fn is_applicable(&self) -> bool {
        self.skipped || self.removals.is_some()
    }
    pub(crate) const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }
    pub(crate) fn analyze(
        ast: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            target: None,
            source: context.get_source_path_with_span().cloned(),
            removals: None,
            skipped: false,
        };
        let method = ast.target().method();
        if !require_index_method(method, context)? {
            return Ok(drop);
        }
        drop.target = OperatorFamilyKey::resolve(ast.target().name(), method, context)?;
        let Some(key) = drop.target() else {
            drop.skipped = ast.if_exists();
            if !drop.skipped {
                report_family_problem(
                    context,
                    format!(
                        "operator family {} does not exist for access method {method:?}",
                        FullName::from_ast_name(ast.target().name())?
                    ),
                )?;
            }
            return Ok(drop);
        };
        if context
            .operator_family(key)
            .is_some_and(|family| family.builtin)
        {
            report_family_problem(
                context,
                format!(
                    "operator family {} is required by the database system",
                    key.name()
                ),
            )?;
            return Ok(drop);
        }
        drop.removals = Self::plan(key, ast.behavior(), drop.source(), context)?;
        Ok(drop)
    }

    fn plan(
        key: &OperatorFamilyKey,
        behavior: &DropBehavior,
        source: Option<&SourcePathWithSpan>,
        context: &mut impl ParseContext,
    ) -> Result<Option<DependencyRemovalPlan>, AnalysisError> {
        let root = DependencyRegistration::operator_family_removal(key);
        let cascade = DropDependencyBehavior::from_ast(behavior).is_cascade();
        let plan = DependencyDropAnalysis::default().resolve_registered_roots(
            context,
            vec![root],
            cascade,
        )?;
        let blocker = match plan {
            Ok(plan) => {
                let source = DependencyRemovalSource::from_family_drop(source);
                if let Some(blocker) = plan.blocking_removal(context, source)? {
                    blocker.clone()
                } else {
                    return Ok(Some(plan));
                }
            }
            Err(blocker) => blocker,
        };
        let name = blocker
            .diagnostic_name(context)
            .map_or_else(|| "a registered dependency".to_owned(), |n| n.to_string());
        report_family_problem(
            context,
            format!(
                "cannot drop operator family {} using {} because of {name}",
                key.name(),
                key.method()
            ),
        )?;
        Ok(None)
    }
    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_operator_family(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::DropOperatorFamily(Box::new(statement)),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::sem::DropOperatorFamily;
    use crate::{
        ast::{Dialect, StatementNode},
        context::{OperatorFamilyInfoRead, ParseContext},
        names::FullName,
        sem::OperatorFamilyKey,
        test_helpers::{conflict_masters::Masters, public_analysis, schema_creation},
    };

    #[test]
    fn extension_member_stays_bound_when_cascade_is_rejected() -> testresult::TestResult {
        let base = schema_creation::child(Masters::new().context().freeze());
        let mut context = schema_creation::apply(
            base,
            "CREATE ACCESS METHOD first_am TYPE INDEX HANDLER handler;",
        )?;
        context.enter_extension_script("family_probe", Some("public"));
        let installed =
            schema_creation::apply(context, "CREATE OPERATOR FAMILY public.ops USING first_am;")?;
        let mut context = schema_creation::child(installed.freeze());
        let sql = public_analysis::statement(
            "DROP OPERATOR FAMILY public.ops USING first_am CASCADE",
            Dialect::postgres(),
        );
        let StatementNode::DropOperatorFamily(ast) = sql.node() else {
            panic!("expected DROP OPERATOR FAMILY");
        };
        let key = OperatorFamilyKey::new(FullName::with_schema("public", "ops"), "first_am");
        context.begin_parameter_type_analysis();
        let drop = DropOperatorFamily::analyze(ast, &mut context)?;
        assert_eq!(drop.target(), Some(&key));
        assert!(!drop.is_applicable());
        let diagnostics = context.analysis_state_mut().take_problems();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code(), "invalid_operator_family_declaration");
        context.finish_analysis(Ok(()))?;
        let context = context.apply_drop_operator_family(&drop)?;
        assert!(context.operator_family(&key).is_some());
        let context = schema_creation::apply(
            context,
            "CREATE OPERATOR FAMILY public.next_family USING first_am;",
        )?;
        assert!(context.problems().is_empty());
        Ok(())
    }
}
