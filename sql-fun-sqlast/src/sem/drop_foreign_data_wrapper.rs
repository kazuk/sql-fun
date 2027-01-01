//! Resolve direct foreign-data wrapper drops and plan their catalog effects.

use std::collections::HashSet;

use crate::{
    ast::{self, ObjectKind},
    context::{
        ForeignDataWrapperId, ParseContext,
        dependency::{DependencyRemovalPlan, DependencyRemovalSource},
        wrapper_removal,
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
    targets: Vec<ForeignDataWrapperId>,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropForeignDataWrapper {
    /// Resolved wrapper identities in statement order, without duplicates.
    pub fn targets(&self) -> &[ForeignDataWrapperId] {
        &self.targets
    }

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
        let mut statement = Self {
            targets: Vec::new(),
            source: context.get_source_path_with_span().cloned(),
            removals: None,
        };
        if statement.resolve_targets(ast, context)? {
            let roots = statement
                .targets
                .iter()
                .copied()
                .map(wrapper_removal)
                .collect();
            statement.removals = DependencyRemovalPlan::analyze_roots(
                context,
                roots,
                DropDependencyBehavior::from_ast(&ast.behavior()).is_cascade(),
                DependencyRemovalSource::from_wrapper_drop(statement.source()),
                AnalysisProblem::drop_foreign_data_wrapper_dependency,
                AnalysisProblem::drop_foreign_data_wrapper_unsupported_removal,
            )?;
        }
        Ok(statement)
    }

    fn resolve_targets(
        &mut self,
        ast: &ast::DropForeignDataWrapper,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let mut seen = HashSet::new();
        let mut applicable = true;
        for name in ast.names() {
            if !seen.insert(name) {
                continue;
            }
            if let Some(id) = context.foreign_data_wrapper_id(name) {
                self.targets.push(id);
            } else if !ast.if_exists() {
                applicable = false;
                let request = OwnershipIdentity::named(
                    ObjectKind::FOREIGN_DATA_WRAPPER,
                    &FullName::from_local_name(name),
                );
                context.report_analysis_problem(AnalysisProblem::ownership_target(
                    OwnershipLookup::not_found(&request).diagnostic(context),
                ))?;
            }
        }
        Ok(applicable)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::{
            BaseParseContext, ForeignDataWrapperInfoRead, ForeignServerInfoRead,
            ForeignTableInfoRead, ParseContext, SchemaFileContext, dependency::DependencyIdentity,
        },
        names::FullName,
        sem::DropForeignDataWrapper,
        test_helpers::{
            ownership_context, public_analysis_statement, schema_creation_child as child,
            schema_postgres,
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
        let mut context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER free;
             CREATE FOREIGN DATA WRAPPER w;
             CREATE SERVER s FOREIGN DATA WRAPPER w;
             CREATE FOREIGN DATA WRAPPER member;
             CREATE EXTENSION probe;
             ALTER EXTENSION probe ADD FOREIGN DATA WRAPPER member;",
            ownership_context(),
        )?;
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
        assert_eq!(drop.targets()[0], free);

        let context = context.apply_drop_foreign_data_wrapper(&drop)?;
        assert_eq!(context.foreign_data_wrapper_id("free"), Some(free));
        assert!(context.foreign_data_wrapper("member").is_some());
        assert!(context.foreign_server("s").is_some());
        let context = schema_postgres("CREATE SERVER next FOREIGN DATA WRAPPER free", context)?;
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
        let name = FullName::with_schema("public", "remote");
        let server = parent.foreign_server("s").unwrap().id();
        let server = DependencyIdentity::foreign_server(server);
        let mapping = parent
            .registered_dependents(&server)
            .iter()
            .find_map(|edge| match edge.dependent() {
                DependencyIdentity::UserMapping(mapping) => Some(mapping),
                _ => None,
            })
            .unwrap();
        let assert_chain = |catalog: &SchemaFileContext, visible| {
            assert_eq!(
                catalog.foreign_data_wrapper("Exact.Name").is_some(),
                visible
            );
            assert!(catalog.foreign_data_wrapper("exact.name").is_some());
            assert_eq!(catalog.foreign_server("s").is_some(), visible);
            assert_eq!(catalog.foreign_table(&name).is_some(), visible);
            assert_eq!(catalog.has_user_mapping(mapping), visible);
        };
        let removed = schema_postgres(
            "DROP FOREIGN DATA WRAPPER IF EXISTS absent, \"Exact.Name\" CASCADE",
            child(parent.clone()),
        )?;
        assert_chain(&removed, false);
        assert_chain(&child(parent.clone()), true);
        Ok(())
    }
}
