//! Resolve direct index drops and plan their registered catalog effects.

use crate::{
    names::{CatalogName, FullName},
    sem::{IndexId, IndexTarget, search_path::postgres_database},
};
use ::sql_fun_core::analysis_problem::DropIndexProblem;
use std::collections::HashSet;

use crate::{
    ast,
    context::{
        OwnedIndex, ParseContext,
        dependency::{DependencyRegistration, DependencyRemovalPlan, DependencyRemovalSource},
    },
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior, SemAst,
        SourcePathWithSpan,
    },
};

/// A written target and its binding before any removals.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct DropIndexTarget {
    /// Original qualification.
    requested: FullName,
    /// Stable identity when an index was found.
    #[getter(copy)]
    id: Option<IndexId>,
    /// Validation failure, independent of diagnostic policy.
    problem: Option<DropIndexProblem>,
}
impl DropIndexTarget {
    fn resolve(
        requested: FullName,
        context: &impl ParseContext,
        if_exists: bool,
        concurrent: bool,
    ) -> Self {
        let mut target = Self {
            requested,
            id: None,
            problem: None,
        };
        target.problem = target.validate(context, if_exists, concurrent);
        target
    }
    fn validate(
        &mut self,
        context: &impl ParseContext,
        if_exists: bool,
        concurrent: bool,
    ) -> Option<DropIndexProblem> {
        let requested = &self.requested;
        if postgres_database(requested.catalog().map(CatalogName::as_str), context).is_err() {
            return Some(DropIndexProblem::cross_database(requested));
        }
        let name = FullName::new(&None, &requested.schema().cloned(), requested.name());
        let lookup = IndexTarget::resolve(context, &name);
        let index = match lookup.index_name() {
            Some(name) => context.get_index_impl(name),
            None => None,
        };
        let Some(index) = index else {
            if let Some(relation) = lookup.relation_name() {
                return Some(DropIndexProblem::wrong_kind(relation));
            }
            if if_exists {
                return None;
            }
            return Some(DropIndexProblem::missing(requested));
        };
        self.id = Some(index.id());
        if index.owning_constraint().is_some() {
            return Some(DropIndexProblem::constraint_owned(index.name()));
        }
        if concurrent
            && let Some(id) = index.target().table_id()
            && let Some((_, table)) = context.get_table_by_id(id)
            && table.is_partitioned()
            && !table.temporary()
        {
            return Some(DropIndexProblem::concurrent("partitioned indexes"));
        }
        None
    }
}

/// A PostgreSQL DROP INDEX statement with its validated catalog effects.
#[derive(Clone, Debug)]
pub struct DropIndex {
    targets: Vec<DropIndexTarget>,
    concurrent: bool,
    if_exists: bool,
    behavior: DropDependencyBehavior,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropIndex {
    /// Whether CONCURRENTLY was specified.
    pub const fn concurrent(&self) -> bool {
        self.concurrent
    }
    /// Lookups in statement order, including repeated references.
    pub fn targets(&self) -> &[DropIndexTarget] {
        &self.targets
    }

    /// Whether an absent target is skipped.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// The requested dependency behavior, including the PostgreSQL default.
    pub const fn behavior(&self) -> DropDependencyBehavior {
        self.behavior
    }

    /// Whether all targets and registered removals passed analysis.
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
        ast: &ast::DropIndex,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_index(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_index(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropIndex,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            targets: Vec::new(),
            concurrent: ast.concurrent(),
            if_exists: ast.if_exists(),
            behavior: DropDependencyBehavior::from_ast(&ast.behavior()),
            source: context.get_source_path_with_span().cloned(),
            removals: None,
        };
        let Some(roots) = statement.resolve_roots(ast, context)? else {
            return Ok(statement);
        };
        statement.removals = DependencyRemovalPlan::analyze_roots(
            context,
            roots,
            statement.behavior.is_cascade(),
            DependencyRemovalSource::from_index_drop(&statement),
            AnalysisProblem::drop_index_dependency,
            AnalysisProblem::drop_index_unsupported_removal,
        )?;
        Ok(statement)
    }

    fn resolve_roots(
        &mut self,
        ast: &ast::DropIndex,
        context: &mut impl ParseContext,
    ) -> Result<Option<Vec<DependencyRegistration>>, AnalysisError> {
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        let mut applicable = true;
        if self.concurrent && (ast.names().len() > 1 || self.behavior.is_cascade()) {
            let reason = if ast.names().len() > 1 {
                "multiple targets"
            } else {
                "CASCADE"
            };
            context.report_analysis_problem(AnalysisProblem::drop_index(
                DropIndexProblem::concurrent(reason),
            ))?;
            applicable = false;
        }
        for name in ast.names() {
            let target = DropIndexTarget::resolve(
                FullName::from_ast_name(name)?,
                context,
                self.if_exists,
                self.concurrent,
            );
            if let Some(problem) = target.problem() {
                applicable = false;
                context.report_analysis_problem(AnalysisProblem::drop_index(problem.clone()))?;
            } else if let Some(id) = target.id()
                && seen.insert(id)
            {
                roots.push(OwnedIndex::drop_registration(id));
            }
            self.targets.push(target);
        }
        if applicable {
            Ok(Some(roots))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::{IndexInfoWrite, ParseContext, dependency::DependencyIdentity},
        names::FullName,
        sem::{DropIndex, ReplicaIdentity},
        test_helpers,
        test_helpers::{
            apply, postgres, schema_creation_child as child,
            set_search_path as configure_search_path,
        },
    };

    #[test]
    fn visible_table_hides_index_even_with_if_exists() -> testresult::TestResult {
        let mut context = postgres(
            "CREATE TABLE ix(k integer);
             CREATE SCHEMA later;
             CREATE TABLE later.t(k integer);
             CREATE INDEX ix ON later.t(k);",
        )?;
        configure_search_path(&mut context, &["public", "later"]);
        let rejected = apply(context, "DROP INDEX IF EXISTS ix")?;
        let name = FullName::with_schema("later", "ix");
        assert!(rejected.as_catalog().get_index_impl(&name).is_some());
        let removed = apply(rejected, "DROP INDEX later.ix")?;
        assert!(removed.as_catalog().get_index_impl(&name).is_none());
        Ok(())
    }

    #[test]
    fn rejected_list_retains_bindings_without_diagnostic_delivery() -> testresult::TestResult {
        let mut context = postgres("CREATE TABLE t (k integer); CREATE INDEX ix ON t(k);")?;
        let statement = test_helpers::public_analysis_statement(
            "DROP INDEX ix, public.ix, absent",
            Dialect::postgres(),
        );
        let StatementNode::DropIndex(ast) = statement.node() else {
            panic!("expected DROP INDEX")
        };
        context.begin_parameter_type_analysis();
        let drop = DropIndex::analyze(ast, &mut context)?;
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        context.finish_analysis(Ok(()))?;
        assert!(!drop.is_applicable());
        let targets = drop.targets();
        assert_eq!(targets.len(), 3);
        let id = targets[0].id().unwrap();
        assert_eq!(targets[1].id(), Some(id));
        assert!(targets[2].problem().is_some());
        let context = context.apply_drop_index(&drop)?;
        assert!(context.as_catalog().get_index_by_id(id).is_some());
        Ok(())
    }

    #[test]
    fn inherited_selection_is_cleared_once_and_stays_clear_after_recreation()
    -> testresult::TestResult {
        let parent = postgres(
            "CREATE TABLE t(k integer NOT NULL); CREATE UNIQUE INDEX ix ON t(k);
             CREATE INDEX other ON t(k); ALTER TABLE t REPLICA IDENTITY USING INDEX ix;",
        )?
        .freeze();
        let table = FullName::with_schema("public", "t");
        let name = FullName::with_schema("public", "ix");
        let id = parent.catalog().get_index_impl(&name).unwrap().id();
        let removed = apply(
            child(parent.clone()),
            "DROP INDEX IF EXISTS absent, ix, public.ix",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.as_catalog().get_index_impl(&name).is_none());
        assert!(removed.as_catalog().get_index_by_id(id).is_none());
        assert_eq!(removed.as_catalog().indexes_for_relation(&table).len(), 1);
        assert!(
            removed
                .as_catalog()
                .dependency_targets(&DependencyIdentity::Index(id))
                .is_empty()
        );
        let recreated = apply(removed, "CREATE UNIQUE INDEX ix ON t(k)")?;
        assert_ne!(
            recreated.as_catalog().get_index_impl(&name).unwrap().id(),
            id
        );
        assert_eq!(
            recreated
                .as_catalog()
                .get_table_impl(&table)
                .unwrap()
                .replica_identity(),
            &ReplicaIdentity::using_index(None)
        );
        assert_eq!(
            parent
                .catalog()
                .get_table_impl(&table)
                .unwrap()
                .replica_identity(),
            &ReplicaIdentity::using_index(Some(&name))
        );
        assert_eq!(parent.catalog().indexes_for_relation(&table).len(), 2);
        Ok(())
    }

    #[test]
    fn grouped_cascade_removes_only_the_dependent_constraint() -> testresult::TestResult {
        let parent = postgres(
            "CREATE TABLE p(k integer); CREATE UNIQUE INDEX ux ON p(k);
             CREATE INDEX spare ON p(k); CREATE TABLE c(k integer, CONSTRAINT fk FOREIGN KEY(k) REFERENCES p(k));
             ALTER INDEX ux RENAME TO renamed;",
        )?
        .freeze();
        let table = FullName::with_schema("public", "c");
        let rejected = apply(child(parent.clone()), "DROP INDEX spare, renamed RESTRICT")?;
        assert!(
            rejected
                .as_catalog()
                .get_index_impl(&FullName::with_schema("public", "spare"))
                .is_some()
        );
        assert!(
            rejected
                .as_catalog()
                .get_table_impl(&table)
                .unwrap()
                .constraint("fk")
                .is_some()
        );
        let removed = apply(child(parent), "DROP INDEX spare, renamed CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(
            removed
                .as_catalog()
                .get_table_impl(&table)
                .unwrap()
                .constraint("fk")
                .is_none()
        );
        assert!(
            removed
                .as_catalog()
                .indexes_for_relation(&FullName::with_schema("public", "p"))
                .is_empty()
        );
        Ok(())
    }
}
