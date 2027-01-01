//! Resolve direct foreign-data wrapper drops and plan their catalog effects.

use ::itertools::{Either, Itertools as _};

use crate::{
    ast::{self, ObjectKind},
    context::{
        DependentForeignData, ParseContext,
        dependency::{DependencyRemovalPlan, DependencyRemovalSource},
    },
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior,
        OwnershipIdentity, OwnershipLookup, SemAst, SourcePathWithSpan,
    },
};

/// A PostgreSQL DROP FOREIGN DATA WRAPPER statement and its analyzed catalog effects.
#[derive(Clone, Debug)]
pub struct DropForeignDataWrapper {
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropForeignDataWrapper {
    /// Whether the statement passed resolution and dependency checks.
    pub const fn is_applicable(&self) -> bool {
        self.removals.is_some()
    }

    /// Location of the initiating statement.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropForeignDataWrapper,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_foreign_data_wrapper(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_foreign_data_wrapper(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropForeignDataWrapper,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let source = context.get_source_path_with_span().cloned();
        let (roots, missing): (Vec<_>, Vec<_>) =
            ast.names().iter().unique().partition_map(|name| {
                match context.foreign_data_wrapper_id(name) {
                    Some(id) => Either::Left(DependentForeignData::drop_registration(id)),
                    None => Either::Right(name),
                }
            });
        let removals = if ast.if_exists() || missing.is_empty() {
            DependencyRemovalPlan::analyze_roots(
                context,
                roots,
                DropDependencyBehavior::from_ast(&ast.behavior()).is_cascade(),
                DependencyRemovalSource::from_wrapper_drop(source.as_ref()),
                AnalysisProblem::drop_foreign_data_wrapper_dependency,
                AnalysisProblem::drop_foreign_data_wrapper_unsupported_removal,
            )?
        } else {
            for name in missing {
                let request = OwnershipIdentity::named(
                    ObjectKind::FOREIGN_DATA_WRAPPER,
                    &FullName::from_local_name(name),
                );
                context.report_analysis_problem(AnalysisProblem::ownership_target(
                    OwnershipLookup::not_found(&request).diagnostic(context),
                ))?;
            }
            None
        };
        Ok(Self { source, removals })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::{ForeignDataWrapperId, ParseContext, dependency::DependencyIdentity},
        names::FullName,
        sem::{AnalysisError, DropForeignDataWrapper},
        test_helpers::{
            ownership_context, public_analysis_statement, schema_creation_child as child,
            schema_postgres,
        },
    };

    fn wrapper_id(context: &impl ParseContext, name: &str) -> Option<ForeignDataWrapperId> {
        context.foreign_data_wrapper_id(name)
    }

    fn has_server(context: &impl ParseContext, name: &str) -> bool {
        context.foreign_server(name).is_some()
    }

    fn apply_drop<C: ParseContext>(
        context: C,
        drop: &DropForeignDataWrapper,
    ) -> Result<C, AnalysisError> {
        context.apply_drop_foreign_data_wrapper(drop)
    }

    #[rstest::rstest]
    #[case(
        "DROP FOREIGN DATA WRAPPER free, missing",
        "ownership_target_not_found"
    )]
    #[case(
        "DROP FOREIGN DATA WRAPPER free, w",
        "drop_foreign_data_wrapper_dependency"
    )]
    #[case(
        "DROP FOREIGN DATA WRAPPER free, w RESTRICT",
        "drop_foreign_data_wrapper_dependency"
    )]
    #[case(
        "DROP FOREIGN DATA WRAPPER free, member RESTRICT",
        "drop_foreign_data_wrapper_dependency"
    )]
    #[case(
        "DROP FOREIGN DATA WRAPPER free, member CASCADE",
        "drop_foreign_data_wrapper_dependency"
    )]
    fn rejected_list_leaves_catalog_intact(
        #[case] sql: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let mut context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER free;
             CREATE FOREIGN DATA WRAPPER w;
             CREATE SERVER s FOREIGN DATA WRAPPER w;
             CREATE FOREIGN DATA WRAPPER member;
             CREATE EXTENSION probe;
             ALTER EXTENSION probe ADD FOREIGN DATA WRAPPER member;",
            ownership_context(),
        )?;
        let free = wrapper_id(&context, "free").unwrap();
        let statement = public_analysis_statement(sql, Dialect::postgres());
        let StatementNode::DropForeignDataWrapper(ast) = statement.node() else {
            panic!("expected DROP FOREIGN DATA WRAPPER");
        };
        context.begin_parameter_type_analysis();
        let drop = DropForeignDataWrapper::analyze(ast, &mut context)?;
        let problems = context.analysis_state_mut().take_problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].code(), diagnostic);
        context.finish_analysis(Ok(()))?;
        assert!(!drop.is_applicable());

        let context = apply_drop(context, &drop)?;
        assert_eq!(wrapper_id(&context, "free"), Some(free));
        assert!(wrapper_id(&context, "member").is_some());
        assert!(has_server(&context, "s"));
        let context = schema_postgres("CREATE SERVER next FOREIGN DATA WRAPPER free", context)?;
        assert!(has_server(&context, "next"));
        Ok(())
    }

    #[test]
    fn cascade_removes_the_inherited_chain_only_in_the_child() -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER \"Exact.Name\";
             CREATE FOREIGN DATA WRAPPER \"exact.name\";
             CREATE SERVER s FOREIGN DATA WRAPPER \"Exact.Name\";
             CREATE FOREIGN TABLE public.remote (k integer) SERVER s;
             CREATE USER MAPPING FOR PUBLIC SERVER s;",
            ownership_context(),
        )?
        .freeze();
        let removed = schema_postgres(
            "DROP FOREIGN DATA WRAPPER IF EXISTS absent, \"Exact.Name\" CASCADE",
            child(parent.clone()),
        )?;
        let original = child(parent);
        check_cascade(&original, &removed);
        Ok(())
    }

    fn check_cascade<C: ParseContext>(original: &C, removed: &C) {
        let name = FullName::with_schema("public", "remote");
        let server = original.foreign_server("s").unwrap().id();
        let server = DependencyIdentity::foreign_server(server);
        let mapping = original
            .registered_dependents(&server)
            .iter()
            .find_map(|edge| match edge.dependent() {
                DependencyIdentity::UserMapping(mapping) => Some(mapping),
                _ => None,
            })
            .unwrap();
        let assert_chain = |catalog: &C, visible| {
            assert_eq!(
                catalog.foreign_data_wrapper("Exact.Name").is_some(),
                visible
            );
            assert!(catalog.foreign_data_wrapper("exact.name").is_some());
            assert_eq!(catalog.foreign_server("s").is_some(), visible);
            assert_eq!(catalog.foreign_table(&name).is_some(), visible);
            assert_eq!(catalog.has_user_mapping(mapping), visible);
        };
        assert_chain(removed, false);
        assert_chain(original, true);
    }
}
