//! Resolve direct foreign-data wrapper drops and plan their catalog effects.

use ::itertools::{Either, Itertools as _};

use crate::{
    ast::{self, ObjectKind},
    context::{
        DependentForeignData, ParseContext,
        dependency::{DependencyDropAnalysis, DependencyRemovalPlan},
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
            match DependencyDropAnalysis::default().resolve_registered_roots(
                context,
                roots,
                DropDependencyBehavior::from_ast(&ast.behavior()).is_cascade(),
            )? {
                Ok(plan) => Some(plan),
                Err(blocker) => {
                    context.report_analysis_problem(
                        AnalysisProblem::drop_foreign_data_wrapper_dependency(
                            blocker.removal_name(context),
                        ),
                    )?;
                    None
                }
            }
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
        context::{ParseContext, dependency::DependencyIdentity},
        names::FullName,
        parse_statements,
        sem::{DropForeignDataWrapper, SemAst},
        test_helpers::{
            create_cache_context, ownership_context, public_analysis_statement,
            schema_creation_child as child, schema_postgres,
        },
    };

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
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER free;
             CREATE FOREIGN DATA WRAPPER w;
             CREATE SERVER s FOREIGN DATA WRAPPER w;
             CREATE FOREIGN DATA WRAPPER member;
             CREATE EXTENSION probe;
             ALTER EXTENSION probe ADD FOREIGN DATA WRAPPER member;",
            ownership_context(),
        )?;
        assert_rejected_list(context, sql, diagnostic)
    }

    fn assert_rejected_list(
        mut context: impl ParseContext,
        sql: &str,
        diagnostic: &str,
    ) -> testresult::TestResult {
        let free = context.foreign_data_wrapper_id("free").unwrap();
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

        let context = context.apply_drop_foreign_data_wrapper(&drop)?;
        assert_eq!(context.foreign_data_wrapper_id("free"), Some(free));
        assert!(context.foreign_data_wrapper("member").is_some());
        assert!(context.foreign_server("s").is_some());
        let statement = parse_statements(
            "CREATE SERVER next FOREIGN DATA WRAPPER free",
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let context =
            SemAst::from_ast(&statement, context, &mut create_cache_context())?.into_context();
        assert!(context.foreign_server("next").is_some());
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
