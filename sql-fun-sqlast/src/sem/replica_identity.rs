//! PostgreSQL replica identity analysis and catalog state.

use crate::{
    ast::{AlterCommand, AlterRelation, ddl::ReplicaIdentity as AstReplicaIdentity},
    context::ParseContext,
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, AnalysisProblem, CreateIndex, CreateTable,
        Kind, SemAst, SourcePathWithSpan, problem::ReplicaIdentityProblem,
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

    pub(crate) fn requires_not_null(
        &self,
        column: &ColumnName,
        context: &impl ParseContext,
    ) -> bool {
        match self {
            Self::UsingIndex(Some(index)) => context
                .get_index_impl(index)
                .is_some_and(|index| index.key_column_names().any(|key| key == column)),
            _ => false,
        }
    }

    pub(crate) fn rename_index(&mut self, old: &FullName, new: &FullName) {
        if let Self::UsingIndex(Some(selected)) = self
            && selected.as_ref() == old
        {
            **selected = new.clone();
        }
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

#[cfg(test)]
mod test_rename_index {
    use crate::names::FullName;
    use crate::sem::replica_identity::ReplicaIdentity;

    #[rstest::rstest]
    #[case::selected(Some("public"))]
    #[case::different_schema(Some("other"))]
    #[case::dropped(None)]
    fn updates_only_the_matching_selected_index(#[case] schema: Option<&str>) {
        let old = FullName::with_schema("public", "key");
        let new = FullName::with_schema("public", "renamed");
        let selected = schema.map(|schema| FullName::with_schema(schema, "key"));
        let mut identity = ReplicaIdentity::using_index(selected.as_ref());
        let expected = if selected.as_ref() == Some(&old) {
            ReplicaIdentity::using_index(Some(&new))
        } else {
            identity.clone()
        };

        identity.rename_index(&old, &new);
        assert_eq!(identity, expected);
    }

    #[rstest::rstest]
    #[case::default(ReplicaIdentity::default())]
    #[case::full(ReplicaIdentity::full())]
    #[case::nothing(ReplicaIdentity::nothing())]
    fn preserves_modes_without_an_index(#[case] mode: ReplicaIdentity) {
        let mut identity = mode.clone();
        identity.rename_index(
            &FullName::with_schema("public", "key"),
            &FullName::with_schema("public", "renamed"),
        );
        assert_eq!(identity, mode);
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

    fn index_problem(
        index: &CreateIndex,
        name: &TableName,
        table: &CreateTable,
    ) -> Option<ReplicaIdentityProblem> {
        if !index.belongs_to(name) {
            return Some(ReplicaIdentityProblem::wrong_index_owner());
        }
        if !index.is_unique() {
            return Some(ReplicaIdentityProblem::nonunique_index());
        }
        if !index.is_immediate() {
            return Some(ReplicaIdentityProblem::deferrable_index());
        }
        if index.has_expression_keys() {
            return Some(ReplicaIdentityProblem::expression_index());
        }
        if index.is_partial() {
            return Some(ReplicaIdentityProblem::partial_index());
        }
        if index.key_column_names().any(|name| {
            !table
                .get_column_def(name)
                .is_some_and(|column| column.is_not_null() == Some(true))
        }) {
            return Some(ReplicaIdentityProblem::nullable_key());
        }
        None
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
                            Self::index_problem(index, name, table)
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

#[cfg(test)]
mod tests {
    use crate::{
        ast::ddl::ReplicaIdentity as AstReplicaIdentity,
        context::BaseParseContext,
        names::FullName,
        sem::{
            Kind, ReplicaIdentity, ReplicaIdentityChange, ReplicaIdentityOutcome,
            problem::ReplicaIdentityProblem,
        },
        test_helpers::column_attributes as catalog,
    };

    #[test]
    fn eligibility_distinguishes_nullable_keys_from_included_columns() -> testresult::TestResult {
        let name = catalog::table_name();
        let mut context = catalog::seed(
            "CREATE TABLE t (id integer NOT NULL, payload integer)",
            "17",
        )?;
        for sql in [
            "CREATE UNIQUE INDEX eligible ON t (id) INCLUDE (payload)",
            "CREATE UNIQUE INDEX nullable ON t (payload)",
        ] {
            context = catalog::apply(context, sql)?.into_context();
        }
        let table = context.get_table(&name).unwrap();
        for (index, expected) in [
            ("eligible", None),
            ("nullable", Some(ReplicaIdentityProblem::nullable_key())),
        ] {
            let index = context
                .get_index(&FullName::with_schema("public", index))
                .unwrap();
            assert_eq!(
                ReplicaIdentityChange::index_problem(index, &name, table),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn analysis_retains_missing_index_without_an_applicable_change() -> testresult::TestResult {
        let mut context = catalog::seed("CREATE TABLE t (id integer NOT NULL)", "17")?;
        let name = catalog::table_name();
        let table = context.get_table(&name).unwrap().clone();
        let change = ReplicaIdentityChange::analyze_action(
            &AstReplicaIdentity::new("i", "missing"),
            &name,
            Some(&table),
            Some(Kind::table()),
            ReplicaIdentityOutcome::applicable(),
            &mut context,
        )?;
        assert_eq!(
            change.outcome(),
            ReplicaIdentityOutcome::rejected(ReplicaIdentityProblem::missing_index())
        );
        assert_eq!(
            change.identity(),
            &ReplicaIdentity::using_index(Some(&FullName::with_schema("public", "missing")))
        );
        assert!(change.resolved_index().is_none());
        Ok(())
    }
}
