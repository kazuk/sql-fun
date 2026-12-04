//! PostgreSQL replica identity analysis and catalog state.

use crate::{
    ast::{AlterCommand, AlterRelation, ddl::ReplicaIdentity as AstReplicaIdentity},
    context::ParseContext,
    names::{FullName, LocalName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, AnalysisProblem, CreateTable, Kind, SemAst,
        SourcePathWithSpan, problem::ReplicaIdentityProblem,
        search_path::expand_relation_search_path,
    },
};

/// The configured mode and, when present, its selected index.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ReplicaIdentity {
    /// Use the table's primary key, if present.
    #[default]
    Default,
    /// Use the full row.
    Full,
    /// Record no identifying information.
    Nothing,
    /// Use a selected index. The association is absent after that index is dropped.
    UsingIndex(Option<Box<FullName>>),
}

impl ReplicaIdentity {
    /// Use every column of the old row.
    pub const fn full() -> Self {
        Self::Full
    }

    /// Record no identity information.
    pub const fn nothing() -> Self {
        Self::Nothing
    }

    /// Configure USING INDEX, retaining the index identity if one is selected.
    pub fn using_index(index: Option<&FullName>) -> Self {
        Self::UsingIndex(index.cloned().map(Box::new))
    }

    pub(crate) fn clear_index(&mut self, index: &FullName) -> bool {
        if let Self::UsingIndex(selected @ Some(_)) = self
            && selected.as_deref() == Some(index)
        {
            *selected = None;
            return true;
        }
        false
    }
}

/// Result of resolving and validating a replica-identity operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplicaIdentityOutcome {
    /// The operation can be applied.
    Applicable,
    /// IF EXISTS skipped a missing relation.
    Skipped,
    /// The relation or index did not meet the requirements.
    Rejected(ReplicaIdentityProblem),
}

impl ReplicaIdentityOutcome {
    /// The statement can change the catalog.
    pub const fn applicable() -> Self {
        Self::Applicable
    }

    /// IF EXISTS skipped a missing table.
    pub const fn skipped() -> Self {
        Self::Skipped
    }

    /// Validation rejected the action for the given reason.
    pub const fn rejected(problem: ReplicaIdentityProblem) -> Self {
        Self::Rejected(problem)
    }

    const fn can_apply(self) -> bool {
        matches!(self, Self::Applicable)
    }

    const fn problem(self) -> Option<ReplicaIdentityProblem> {
        if let Self::Rejected(problem) = self {
            Some(problem)
        } else {
            None
        }
    }
}

/// An analyzed replica-identity action.
#[derive(Clone, Debug)]
pub struct ReplicaIdentityChange {
    identity: ReplicaIdentity,
    outcome: ReplicaIdentityOutcome,
    resolved_index: Option<FullName>,
    resolved_relation_kind: Option<Kind>,
}

impl ReplicaIdentityChange {
    /// The requested identity and the selected index name when applicable.
    pub const fn identity(&self) -> &ReplicaIdentity {
        &self.identity
    }

    /// The index that matched the table's schema, including an ineligible match.
    pub const fn resolved_index(&self) -> Option<&FullName> {
        self.resolved_index.as_ref()
    }

    /// The kind of relation that matched the lookup, if one exists.
    pub const fn resolved_relation_kind(&self) -> Option<Kind> {
        self.resolved_relation_kind
    }

    /// The completed applicability outcome.
    pub const fn outcome(&self) -> ReplicaIdentityOutcome {
        self.outcome
    }

    /// Whether this action can update the catalog.
    pub const fn can_apply(&self) -> bool {
        self.outcome.can_apply()
    }

    fn from_command(command: &AlterCommand) -> Option<&AstReplicaIdentity> {
        match command {
            AlterCommand::Postgres(command) => command.replica_identity(),
            _ => None,
        }
    }

    pub(crate) fn is_ast_relation(ast: &AlterRelation) -> bool {
        ast.commands()
            .iter()
            .any(|command| Self::from_command(command).is_some())
    }

    pub(crate) fn analyze_relation(
        ast: &AlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("ALTER TABLE source");
        };
        let requested = FullName::from_ast_name(ast.name())?;
        let binding = expand_relation_search_path(context, &requested, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        });
        let name = TableName::from(binding.as_ref().map_or(&requested, |(key, _)| key).clone());
        let kind = binding.map(|(_, kind)| kind);
        let table = if kind == Some(Kind::Table) {
            context.get_table_impl(name.full_name()).cloned()
        } else {
            None
        };
        let target = Self::target_outcome(ast, kind, table.is_some());
        if let Some(problem) = target.problem() {
            context.report_analysis_problem(AnalysisProblem::replica_identity(
                name.full_name(),
                problem,
            ))?;
        }
        let commands = ast
            .commands()
            .iter()
            .filter_map(Self::from_command)
            .map(|action| {
                Self::analyze_action(action, &name, table.as_ref(), kind, target, context)
                    .map(|change| AlterObjSubCommand::replica_identity(&change))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SemAst::alter_table(&AlterTable::analyzed_table_actions(
            &name,
            table.as_ref().map(|_| &name),
            &commands,
            source,
        )))
    }

    fn target_outcome(
        ast: &AlterRelation,
        kind: Option<Kind>,
        has_table: bool,
    ) -> ReplicaIdentityOutcome {
        if kind.is_none() && ast.if_exists() {
            return ReplicaIdentityOutcome::skipped();
        }
        if kind == Some(Kind::MaterializedView) {
            return ReplicaIdentityOutcome::rejected(
                ReplicaIdentityProblem::materialized_view_unsupported(),
            );
        }
        if !has_table || !ast.kind().supports_table_column_attributes() {
            return ReplicaIdentityOutcome::rejected(ReplicaIdentityProblem::invalid_target());
        }
        if ast
            .commands()
            .iter()
            .any(|command| Self::from_command(command).is_none())
        {
            return ReplicaIdentityOutcome::rejected(
                ReplicaIdentityProblem::mixed_operations_unsupported(),
            );
        }
        ReplicaIdentityOutcome::applicable()
    }

    fn analyze_action(
        action: &AstReplicaIdentity,
        name: &TableName,
        table: Option<&CreateTable>,
        resolved_relation_kind: Option<Kind>,
        mut outcome: ReplicaIdentityOutcome,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut resolved_index = None;
        let identity = match action.mode() {
            "d" => ReplicaIdentity::default(),
            "f" => ReplicaIdentity::full(),
            "n" => ReplicaIdentity::nothing(),
            "i" => {
                let relation = name.full_name();
                let requested = FullName::new(
                    &relation.catalog().cloned(),
                    &relation.schema().cloned(),
                    &LocalName::from(action.index()),
                );
                if let Some(table) = table.filter(|_| outcome.can_apply()) {
                    let index = context.get_index_impl(&requested);
                    resolved_index = index.map(|index| index.name().clone());
                    let problem = index
                        .map_or(Some(ReplicaIdentityProblem::missing_index()), |index| {
                            index.replica_identity_problem(name, table)
                        });
                    if let Some(problem) = problem {
                        context.report_analysis_problem(AnalysisProblem::replica_identity(
                            &requested, problem,
                        ))?;
                        outcome = ReplicaIdentityOutcome::rejected(problem);
                    }
                }
                ReplicaIdentity::using_index(Some(&requested))
            }
            _ => return AnalysisError::raise_unexpected_input("replica identity mode"),
        };
        Ok(Self {
            identity,
            outcome,
            resolved_index,
            resolved_relation_kind,
        })
    }
}
