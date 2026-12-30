//! Standalone removal of a method-qualified PostgreSQL operator family.
use crate::{
    ast::{DropAccessMethodObject as Syntax, DropBehavior},
    context::{
        DependentOperatorFamily, ParseContext,
        dependency::{DependencyRemovalPlan, DependencyRemovalSource},
    },
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior, SemAst,
        SourcePathWithSpan,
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
        drop.removals = Self::plan(key, ast.behavior(), drop.source(), context)?;
        Ok(drop)
    }

    fn plan(
        key: &OperatorFamilyKey,
        behavior: &DropBehavior,
        source: Option<&SourcePathWithSpan>,
        context: &mut impl ParseContext,
    ) -> Result<Option<DependencyRemovalPlan>, AnalysisError> {
        let root = DependentOperatorFamily::drop_registration(
            context
                .operator_family_id(key)
                .expect("resolved operator family"),
        );
        let cascade = DropDependencyBehavior::from_ast(behavior).is_cascade();
        DependencyRemovalPlan::analyze_roots(
            context,
            vec![root],
            cascade,
            DependencyRemovalSource::from_family_drop(source),
            |name| {
                AnalysisProblem::invalid_operator_family_declaration(format!(
                    "a dependency involving {name} blocks the operator family drop"
                ))
            },
            |name| {
                AnalysisProblem::invalid_operator_family_declaration(format!(
                    "cannot drop the operator family because {name} cannot be removed"
                ))
            },
        )
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_operator_family(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_operator_family(statement),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::{
            DependentOperatorFamily, ExtensionInfoRead, OperatorFamilyInfoRead,
            OperatorFamilyInfoWrite, ParseContext, dependency::DependencyIdentity,
        },
        names::FullName,
        sem::{DropOperatorFamily, OperatorFamilyKey, operator_family::seed},
        test_helpers,
        test_helpers::Masters,
    };

    #[test]
    fn seeded_family_protection_applies_to_direct_and_indirect_removal() -> testresult::TestResult {
        let file = ::tempfile::NamedTempFile::new()?;
        std::fs::write(
            file.path(),
            r#"[
            {"schema":"public","name":"custom","access_method":"btree","functions":[],
             "operators":[[3,["pg_catalog","int4",false],["pg_catalog","int4",false],["pg_catalog","="],null,"loose"]]},
            {"schema":"pg_catalog","name":"integer_ops","access_method":"btree","operators":[],
             "functions":[[1,["pg_catalog","int4",false],["pg_catalog","int4",false],["pg_catalog","btint4cmp"],null]]}
        ]"#,
        )?;
        let families = seed::load(file.path(), std::convert::identity)?;
        let mut context = test_helpers::apply(
            test_helpers::schema_creation_child(Masters::new().context().freeze()),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler; CREATE EXTENSION probe;",
        )?;
        for family in families.values() {
            context = context.publish_operator_family(&family.snapshot_for_ddl());
        }
        let custom = OperatorFamilyKey::new(FullName::with_schema("public", "custom"), "btree");
        let protected =
            OperatorFamilyKey::new(FullName::with_schema("pg_catalog", "integer_ops"), "btree");
        context.register_dependency(
            DependencyIdentity::extension(context.extension_definition("probe").unwrap().id()),
            DependentOperatorFamily::drop_registration(
                context.operator_family_id(&protected).unwrap(),
            ),
        );
        let parent = context.freeze();
        let dropped = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR FAMILY public.custom USING btree;",
        )?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        assert!(dropped.operator_family(&custom).is_none());
        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent),
            "DROP EXTENSION probe CASCADE;",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert!(rejected.extension_exists("probe"));
        assert!(rejected.operator_family(&protected).is_some());
        Ok(())
    }

    #[test]
    fn extension_member_stays_bound_when_cascade_is_rejected() -> testresult::TestResult {
        let base = test_helpers::schema_creation_child(Masters::new().context().freeze());
        let mut context = test_helpers::apply(
            base,
            "CREATE ACCESS METHOD first_am TYPE INDEX HANDLER handler;",
        )?;
        context.enter_extension_script("family_probe", Some("public"));
        let installed =
            test_helpers::apply(context, "CREATE OPERATOR FAMILY public.ops USING first_am;")?;
        let mut context = test_helpers::schema_creation_child(installed.freeze());
        let sql = test_helpers::public_analysis_statement(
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
        let context = test_helpers::apply(
            context,
            "CREATE OPERATOR FAMILY public.next_family USING first_am;",
        )?;
        assert!(context.problems().is_empty());
        Ok(())
    }
}
