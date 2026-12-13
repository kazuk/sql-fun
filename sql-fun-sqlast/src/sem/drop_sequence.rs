use ::sql_fun_core::analysis_problem::{DropSequenceProblem, SequenceProblem};

use crate::{
    ast::{self, ObjectKind},
    context::{
        ParseContext,
        dependency::{DependencyDropAnalysis, DependencyIdentity, DependencyRegistration},
    },
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior, Kind,
        OwnershipIdentity, SemAst, SequenceId, SequenceLookup, SourcePathWithSpan,
    },
};

/// The catalog outcome for one written DROP SEQUENCE target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropSequenceLookup {
    /// The exact sequence selected for removal.
    Resolved(SequenceId),
    /// No visible relation has the requested name.
    Missing,
    /// The visible relation has a different kind.
    WrongKind(FullName, Kind),
    /// The qualifier does not identify the selected database.
    CrossDatabase,
    /// An extension requires this sequence.
    ExtensionMember(FullName),
}

/// A written sequence target and its completed catalog lookup.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct DropSequenceTarget {
    /// Name and qualification supplied by the statement.
    requested: FullName,
    /// Result of resolving and validating the target.
    lookup: DropSequenceLookup,
}

impl DropSequenceTarget {
    fn resolve(requested: FullName, context: &impl ParseContext) -> Self {
        let lookup = Self::lookup_target(&requested, context);
        Self { requested, lookup }
    }

    fn lookup_target(target: &FullName, context: &impl ParseContext) -> DropSequenceLookup {
        match SequenceLookup::resolve(target, context) {
            SequenceLookup::Resolved(id) => Self::validate_sequence(id, context),
            SequenceLookup::WrongKind(name, kind) => DropSequenceLookup::WrongKind(name, kind),
            SequenceLookup::Missing => DropSequenceLookup::Missing,
            SequenceLookup::CrossDatabase => DropSequenceLookup::CrossDatabase,
        }
    }

    fn validate_sequence(id: SequenceId, context: &impl ParseContext) -> DropSequenceLookup {
        let Some((name, _)) = context.get_sequence_by_id(id) else {
            return DropSequenceLookup::Missing;
        };
        let member = OwnershipIdentity::named(ObjectKind::SEQUENCE, name);
        if let Some(extension) = context.extension_membership(&member)
            && context.active_extension() != Some(extension)
        {
            return DropSequenceLookup::ExtensionMember(name.clone());
        }
        DropSequenceLookup::Resolved(id)
    }

    fn problem(&self, if_exists: bool) -> Option<AnalysisProblem> {
        if self.lookup == DropSequenceLookup::Missing && !if_exists {
            return Some(AnalysisProblem::sequence_not_found(&self.requested));
        }
        let problem = match &self.lookup {
            DropSequenceLookup::Resolved(_) | DropSequenceLookup::Missing => return None,
            DropSequenceLookup::WrongKind(name, _) => DropSequenceProblem::WrongKind(name.into()),
            DropSequenceLookup::CrossDatabase => {
                DropSequenceProblem::CrossDatabase((&self.requested).into())
            }
            DropSequenceLookup::ExtensionMember(name) => {
                DropSequenceProblem::ExtensionMember(name.into())
            }
        };
        Some(AnalysisProblem::Sequence(SequenceProblem::Drop(problem)))
    }
}

/// A PostgreSQL DROP SEQUENCE statement and its validated catalog effects.
#[derive(Clone, Debug)]
pub struct DropSequence {
    source: Option<SourcePathWithSpan>,
    targets: Vec<DropSequenceTarget>,
    if_exists: bool,
    behavior: DropDependencyBehavior,
    dependency_blocker: Option<DependencyIdentity>,
    removals: Vec<SequenceId>,
    applicable: bool,
    dependency_removals: Vec<DependencyRegistration>,
}

impl DropSequence {
    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropSequence,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_sequence(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::DropSequence(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropSequence,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            source: context.get_source_path_with_span().cloned(),
            targets: Vec::new(),
            if_exists: ast.if_exists(),
            behavior: DropDependencyBehavior::from_ast(&ast.behavior()),
            dependency_blocker: None,
            removals: Vec::new(),
            applicable: true,
            dependency_removals: Vec::new(),
        };
        for target in ast.targets() {
            drop.resolve_target(FullName::from_ast_name(target)?, context)?;
        }
        if drop.applicable {
            drop.plan_dependencies(context)?;
        }
        Ok(drop)
    }

    fn resolve_target(
        &mut self,
        name: FullName,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let target = DropSequenceTarget::resolve(name, context);
        let problem = match target.lookup() {
            DropSequenceLookup::Resolved(id) => self.plan_target(*id, context)?,
            _ => target.problem(self.if_exists),
        };
        self.targets.push(target);
        if let Some(problem) = problem {
            self.applicable = false;
            context.report_analysis_problem(problem)?;
        }
        Ok(())
    }

    fn plan_target(
        &mut self,
        id: SequenceId,
        context: &impl ParseContext,
    ) -> Result<Option<AnalysisProblem>, AnalysisError> {
        let Some((name, sequence)) = context.get_sequence_by_id(id) else {
            return AnalysisError::raise_unexpected_none("resolved DROP SEQUENCE target");
        };
        if let Some((table, column)) = sequence.identity_owner() {
            let Some((owner, _)) = context.get_table_by_id(table) else {
                return AnalysisError::raise_unexpected_none("identity sequence owner");
            };
            let problem = DropSequenceProblem::IdentityDependency(
                name.into(),
                owner.into(),
                column.as_str().into(),
            );
            return Ok(Some(AnalysisProblem::Sequence(SequenceProblem::Drop(
                problem,
            ))));
        }
        if !self.removals.contains(&id) {
            self.removals.push(id);
        }
        Ok(None)
    }

    fn plan_dependencies(&mut self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        let targets = self
            .removals
            .iter()
            .cloned()
            .map(DependencyIdentity::Sequence)
            .collect::<Vec<_>>();
        match DependencyDropAnalysis::default().resolve_all(
            context,
            &targets,
            self.behavior.is_cascade(),
        )? {
            Ok(removals) => self.dependency_removals = removals,
            Err(dependent) => self.reject_dependency(dependent, context)?,
        }
        Ok(())
    }

    fn reject_dependency(
        &mut self,
        dependent: DependencyIdentity,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.applicable = false;
        let Some(name) = dependent.diagnostic_name(context) else {
            return AnalysisError::raise_unexpected_input(
                "sequence removal blocked by a dependency without a diagnostic name",
            );
        };
        let problem = DropSequenceProblem::Dependency(name);
        self.dependency_blocker = Some(dependent);
        context.report_analysis_problem(AnalysisProblem::Sequence(SequenceProblem::Drop(problem)))
    }

    /// Written targets in statement order, including skipped and rejected targets.
    pub fn targets(&self) -> &[DropSequenceTarget] {
        &self.targets
    }

    /// Whether missing targets can be skipped.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// Requested dependency behavior.
    pub const fn behavior(&self) -> DropDependencyBehavior {
        self.behavior
    }

    /// The registered dependency that prevented restrictive removal, if any.
    pub const fn dependency_blocker(&self) -> Option<&DependencyIdentity> {
        self.dependency_blocker.as_ref()
    }

    /// Whether the statement can be applied.
    pub const fn applicable(&self) -> bool {
        self.applicable
    }

    /// Location of the DROP SEQUENCE statement, when available.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) fn removals(&self) -> &[SequenceId] {
        &self.removals
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, SequenceInfoRead, SequenceInfoWrite},
        names::FullName,
        sem::{DropSequenceLookup, Kind, SemAst},
        test_helpers::{
            create_cache_context,
            ownership::ownership_statement,
            schema_creation::{apply, child, postgres},
        },
    };

    #[test]
    fn retains_targets_when_diagnostics_are_discarded() -> testresult::TestResult {
        let mut parent = postgres("CREATE SEQUENCE public.s; CREATE TABLE public.t (id integer);")?;
        parent.enter_extension_script("test_extension", Some("public"));
        let parent = apply(parent, "CREATE SEQUENCE public.member;")?.freeze();
        let mut context = child(parent);
        let statement = ownership_statement(
            "DROP SEQUENCE IF EXISTS public.s, public.missing, public.t, other.public.s, public.member",
        )?;
        context.begin_parameter_type_analysis();
        let ast = SemAst::from_ast_node(&statement, &mut context, &mut create_cache_context())?;
        let SemAst::DropSequence(drop) = ast else {
            panic!("expected a sequence drop");
        };
        let diagnostics = context.analysis_state_mut().take_problems();
        context.finish_analysis(Ok(()))?;
        assert_eq!(diagnostics.len(), 3);
        assert!(!drop.applicable());
        assert!(drop.if_exists());

        let sequence = FullName::with_schema("public", "s");
        let targets = drop.targets();
        assert_eq!(targets.len(), 5);
        assert_eq!(targets[0].requested(), &sequence);
        assert_eq!(
            targets[0].lookup(),
            &DropSequenceLookup::Resolved(context.get_sequence_impl(&sequence).unwrap().id())
        );
        assert_eq!(
            targets[1].requested(),
            &FullName::with_schema("public", "missing")
        );
        assert_eq!(targets[1].lookup(), &DropSequenceLookup::Missing);
        assert_eq!(
            targets[2].lookup(),
            &DropSequenceLookup::WrongKind(FullName::with_schema("public", "t"), Kind::Table)
        );
        assert_eq!(targets[3].requested().to_string(), "other.public.s");
        assert_eq!(targets[3].lookup(), &DropSequenceLookup::CrossDatabase);
        assert_eq!(
            targets[4].lookup(),
            &DropSequenceLookup::ExtensionMember(FullName::with_schema("public", "member")),
        );
        let context = context.apply_drop_sequence(&drop)?;
        assert!(context.get_sequence_impl(&sequence).is_some());
        assert!(context.problems().is_empty());
        Ok(())
    }
}
