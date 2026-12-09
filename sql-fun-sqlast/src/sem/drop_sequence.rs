use ::sql_fun_core::analysis_problem::DropSequenceProblem;

use crate::{
    ast::{self, ObjectKind},
    context::{
        ParseContext,
        dependency::{DependencyDropAnalysis, DependencyIdentity, DependencyRegistration},
    },
    names::{CatalogName, FullName},
    sem::{
        AnalysisError, AnalysisProblem, DropDependencyBehavior, Kind, OwnershipIdentity,
        SourcePathWithSpan,
        search_path::{expand_relation_search_path, postgres_database},
    },
};

/// A PostgreSQL DROP SEQUENCE statement and its validated catalog effects.
#[derive(Clone, Debug)]
pub struct DropSequence {
    source: Option<SourcePathWithSpan>,
    removals: Vec<FullName>,
    applicable: bool,
    dependency_removals: Vec<DependencyRegistration>,
}

impl DropSequence {
    pub(crate) fn analyze(
        ast: &ast::DropSequence,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            source: context.get_source_path_with_span().cloned(),
            removals: Vec::new(),
            applicable: true,
            dependency_removals: Vec::new(),
        };
        for target in ast.targets() {
            drop.resolve_target(&FullName::from_ast_name(target)?, ast.if_exists(), context)?;
        }
        if drop.applicable {
            drop.plan_dependencies(ast.behavior(), context)?;
        }
        Ok(drop)
    }

    fn resolve_target(
        &mut self,
        target: &FullName,
        if_exists: bool,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if postgres_database(target.catalog().map(CatalogName::as_str), context).is_err() {
            self.applicable = false;
            return context.report_analysis_problem(AnalysisProblem::DropSequence(
                DropSequenceProblem::CrossDatabase(target.into()),
            ));
        }
        let name = FullName::new(&None, &target.schema().cloned(), target.name());
        let resolved = expand_relation_search_path(context, &name, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        });
        let problem = match resolved {
            Some((name, Kind::Sequence)) => {
                let member = OwnershipIdentity::named(ObjectKind::SEQUENCE, &name);
                if let Some(extension) = context.extension_membership(&member)
                    && context.active_extension() != Some(extension)
                {
                    Some(AnalysisProblem::DropSequence(
                        DropSequenceProblem::ExtensionMember((&name).into()),
                    ))
                } else {
                    if !self.removals.contains(&name) {
                        self.removals.push(name);
                    }
                    None
                }
            }
            Some((name, _)) => Some(AnalysisProblem::DropSequence(
                DropSequenceProblem::WrongKind((&name).into()),
            )),
            None if if_exists => None,
            None => Some(AnalysisProblem::sequence_not_found(target)),
        };
        if let Some(problem) = problem {
            self.applicable = false;
            context.report_analysis_problem(problem)?;
        }
        Ok(())
    }

    fn plan_dependencies(
        &mut self,
        behavior: ast::DropBehavior,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let targets = self
            .removals
            .iter()
            .cloned()
            .map(DependencyIdentity::Sequence)
            .collect::<Vec<_>>();
        match DependencyDropAnalysis::default().resolve_all(
            context,
            &targets,
            DropDependencyBehavior::from_ast(&behavior).is_cascade(),
        ) {
            Ok(removals) => self.dependency_removals = removals,
            Err(dependent) => {
                self.applicable = false;
                let Some(name) = dependent.diagnostic_name() else {
                    return AnalysisError::raise_unexpected_input(
                        "sequence removal blocked by a dependency without a diagnostic name",
                    );
                };
                context.report_analysis_problem(AnalysisProblem::DropSequence(
                    DropSequenceProblem::Dependency(name.into()),
                ))?;
            }
        }
        Ok(())
    }

    /// Whether the statement can be applied.
    pub const fn applicable(&self) -> bool {
        self.applicable
    }

    /// Location of the DROP SEQUENCE statement, when available.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) fn removals(&self) -> &[FullName] {
        &self.removals
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }
}
