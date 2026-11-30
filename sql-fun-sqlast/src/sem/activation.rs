//! Resolved PostgreSQL trigger and rewrite-rule activation changes.

use crate::{
    ast::{AlterCommand, AlterRelation, AlterRelationKind, ddl::AlterOperation},
    context::ParseContext,
    names::{FullName, LocalName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, AnalysisProblem, CreateTable, Kind,
        RelationAlteration, RuleIdentity, SemAst, SourcePathWithSpan, TriggerIdentity,
        problem::{RuleProblem, TriggerProblem, ViewProblem},
        search_path::expand_relation_search_path,
    },
};

/// PostgreSQL activation mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ActivationMode {
    #[default]
    /// Fire in origin and local replication roles.
    Ordinary,
    /// Do not fire.
    Disabled,
    /// Fire in the replica replication role.
    Replica,
    /// Fire in all replication roles.
    Always,
}

/// Objects requested by an activation command.
#[derive(Clone, Debug)]
pub enum ActivationSelector {
    /// A named trigger on the target relation.
    Trigger(String),
    /// All triggers, including internal triggers.
    AllTriggers,
    /// All non-internal triggers.
    UserTriggers,
    /// A named rewrite rule on the target relation.
    Rule(String),
}

/// An exact catalog identity affected by an activation operation.
#[derive(Clone, Debug)]
pub enum ActivationIdentity {
    /// A resolved trigger.
    Trigger(TriggerIdentity),
    /// A resolved rewrite rule.
    Rule(RuleIdentity),
}

/// Semantic outcome of one activation subcommand.
#[derive(Clone, Debug)]
pub enum ActivationOutcome {
    /// The resolved set, which may be empty.
    Resolved(Vec<ActivationIdentity>),
    /// The target relation was absent and IF EXISTS was supplied.
    Skipped,
    /// The requested alteration failed validation.
    Rejected,
}

/// Requested mode and resolved effects. All affected identities receive the requested mode.
#[derive(Clone, Debug)]
pub struct ActivationChange {
    /// Object selector supplied by SQL.
    selector: ActivationSelector,
    /// Resulting mode for every resolved identity.
    mode: ActivationMode,
    /// Resolved effects or reason no effects are applicable.
    outcome: ActivationOutcome,
}

impl ActivationChange {
    /// Object selector supplied by SQL.
    pub const fn selector(&self) -> &ActivationSelector {
        &self.selector
    }

    /// Resulting mode for every resolved identity.
    pub const fn mode(&self) -> ActivationMode {
        self.mode
    }

    /// Resolved effects or reason no effects are applicable.
    pub const fn outcome(&self) -> &ActivationOutcome {
        &self.outcome
    }

    pub(crate) const fn can_apply(&self) -> bool {
        matches!(self.outcome, ActivationOutcome::Resolved(_))
    }

    fn from_ast(command: &AlterCommand) -> Option<Self> {
        let AlterCommand::Postgres(command) = command else {
            return None;
        };
        use ActivationMode::{Always, Disabled, Ordinary, Replica};
        use ActivationSelector::{AllTriggers, Rule, Trigger, UserTriggers};
        let name = command.name();
        let (selector, mode) = match command.operation() {
            AlterOperation::EnableTrigger => (Trigger(name.clone()), Ordinary),
            AlterOperation::DisableTrigger => (Trigger(name.clone()), Disabled),
            AlterOperation::EnableReplicaTrigger => (Trigger(name.clone()), Replica),
            AlterOperation::EnableAlwaysTrigger => (Trigger(name.clone()), Always),
            AlterOperation::EnableTriggerAll => (AllTriggers, Ordinary),
            AlterOperation::DisableTriggerAll => (AllTriggers, Disabled),
            AlterOperation::EnableTriggerUser => (UserTriggers, Ordinary),
            AlterOperation::DisableTriggerUser => (UserTriggers, Disabled),
            AlterOperation::EnableRule => (Rule(name.clone()), Ordinary),
            AlterOperation::DisableRule => (Rule(name.clone()), Disabled),
            AlterOperation::EnableReplicaRule => (Rule(name.clone()), Replica),
            AlterOperation::EnableAlwaysRule => (Rule(name.clone()), Always),
            _ => return None,
        };
        Some(Self {
            selector,
            mode,
            outcome: ActivationOutcome::Rejected,
        })
    }

    fn resolve(
        &self,
        context: &mut impl ParseContext,
        relation: &FullName,
        recurse: bool,
    ) -> Result<ActivationOutcome, AnalysisError> {
        let identities = match &self.selector {
            ActivationSelector::Rule(name) => {
                let identity = RuleIdentity::new(relation, name);
                if context.rule(&identity).is_none() {
                    context.report_analysis_problem(AnalysisProblem::rule(
                        &RuleProblem::missing(&identity),
                    ))?;
                    return Ok(ActivationOutcome::Rejected);
                }
                vec![ActivationIdentity::Rule(identity)]
            }
            ActivationSelector::Trigger(name) => {
                let name = FullName::new(
                    &relation.catalog().cloned(),
                    &relation.schema().cloned(),
                    &LocalName::from(name.as_str()),
                );
                let identity = TriggerIdentity::postgres(relation, &name);
                if context.trigger(&identity).is_none() {
                    context.report_analysis_problem(AnalysisProblem::trigger(
                        &TriggerProblem::missing(&identity),
                    ))?;
                    return Ok(ActivationOutcome::Rejected);
                }
                let mut identities = vec![ActivationIdentity::Trigger(identity.clone())];
                if recurse {
                    identities.extend(
                        context
                            .partition_trigger_clones(&identity)
                            .into_iter()
                            .map(ActivationIdentity::Trigger),
                    );
                }
                identities
            }
            ActivationSelector::AllTriggers | ActivationSelector::UserTriggers => {
                let user_only = matches!(self.selector, ActivationSelector::UserTriggers);
                let mut selected = Vec::new();
                for (identity, internal) in
                    context.relation_activation_triggers(relation, !user_only)
                {
                    if user_only && internal {
                        continue;
                    }
                    if recurse {
                        selected.extend(
                            context
                                .partition_trigger_clones(&identity)
                                .into_iter()
                                .map(ActivationIdentity::Trigger),
                        );
                    }
                    selected.push(ActivationIdentity::Trigger(identity));
                }
                selected
            }
        };
        Ok(ActivationOutcome::Resolved(identities))
    }

    pub(crate) fn is_ast_relation(ast: &AlterRelation) -> bool {
        !matches!(ast.kind(), AlterRelationKind::ForeignTable)
            && ast
                .commands()
                .iter()
                .any(|command| Self::from_ast(command).is_some())
    }

    pub(crate) fn analyze(
        ast: &AlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Option<SemAst>, AnalysisError> {
        if !Self::is_ast_relation(ast) {
            return Ok(None);
        }
        let changes = ast.commands().iter().map(Self::from_ast);
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("ALTER TABLE source");
        };
        let requested = FullName::from_ast_name(ast.name())?;
        let binding = expand_relation_search_path(context, &requested, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        });
        let table = TableName::from(requested);
        let target = match &binding {
            Some((name, Kind::Table)) if matches!(ast.kind(), AlterRelationKind::Table) => {
                Some(TableName::from(name.clone()))
            }
            Some((_, Kind::View | Kind::MaterializedView)) => {
                context.report_analysis_problem(AnalysisProblem::view(
                    &ViewProblem::invalid_alter(),
                ))?;
                None
            }
            None if ast.if_exists() => None,
            _ => {
                context.report_analysis_problem(AnalysisProblem::table_not_found(&table))?;
                None
            }
        };
        let mut commands = Vec::new();
        let mut companion_commands = Vec::new();
        for (command, change) in ast.commands().iter().zip(changes) {
            if let Some(mut change) = change {
                change.outcome = match &target {
                    Some(target) => {
                        let recurse = !ast.only()
                            && context
                                .get_table_impl(target.full_name())
                                .is_some_and(CreateTable::is_partitioned);
                        change.resolve(context, target.full_name(), recurse)?
                    }
                    None if binding.is_none() && ast.if_exists() => ActivationOutcome::Skipped,
                    None => ActivationOutcome::Rejected,
                };
                commands.push(AlterObjSubCommand::Activation(change));
            } else {
                companion_commands.push(command.clone());
            }
        }
        if target.is_some() && !companion_commands.is_empty() {
            // Analyze the other ALTER passes through their normal staging path.
            let companion = ast.with_commands(companion_commands);
            let statement = RelationAlteration::from_ast_inner(&companion, context, Some(source))?;
            return match statement {
                SemAst::AlterTable(table) => Ok(Some(SemAst::AlterTable(
                    table.with_activation_commands(commands),
                ))),
                rejected => Ok(Some(rejected)),
            };
        }
        Ok(Some(SemAst::alter_table(&AlterTable::resolved_commands(
            &table,
            target.as_ref(),
            &commands,
            source,
        ))))
    }
}

#[cfg(test)]
mod test_activation {
    use crate::{
        ast::Dialect,
        context::{ParseContext, RuleInfoRead, TableInfoRead, TriggerInfoRead},
        names::{ColumnName, FullName},
        sem::{
            ActivationChange, ActivationIdentity, ActivationMode, ActivationOutcome,
            ActivationSelector, RuleIdentity, TriggerIdentity,
        },
        test_helpers::{TestParseContext, schema_creation, trigger},
    };

    #[rstest::rstest]
    #[case::all(false, true, true, true)]
    #[case::user(true, true, false, true)]
    #[case::only(false, false, true, false)]
    fn set_selection_uses_catalog_membership_and_clone_links(
        #[case] user_only: bool,
        #[case] recurse: bool,
        #[case] includes_internal: bool,
        #[case] includes_clone: bool,
    ) -> testresult::TestResult {
        let parent = FullName::with_schema("public", "items");
        let partition = FullName::with_schema("public", "child_items");
        let user_name = FullName::with_schema("public", "audit");
        let user = TriggerIdentity::postgres(&parent, &user_name);
        let internal =
            TriggerIdentity::postgres(&parent, &FullName::with_schema("public", "internal"));
        let cloned = TriggerIdentity::postgres(&partition, &user_name);
        let mut context = TestParseContext::default();
        context
            .setup_activation_triggers(&parent, &[(user.clone(), false), (internal.clone(), true)]);
        context.setup_partition_trigger_clones(&user, std::slice::from_ref(&cloned));
        context.setup_partition_trigger_clones(&internal, &[]);

        let change = ActivationChange {
            selector: if user_only {
                ActivationSelector::UserTriggers
            } else {
                ActivationSelector::AllTriggers
            },
            mode: ActivationMode::Disabled,
            outcome: ActivationOutcome::Rejected,
        };
        let ActivationOutcome::Resolved(identities) =
            change.resolve(&mut context, &parent, recurse)?
        else {
            panic!("expected resolved activation set");
        };
        let identities: Vec<_> = identities
            .into_iter()
            .map(|identity| match identity {
                ActivationIdentity::Trigger(identity) => identity,
                ActivationIdentity::Rule(_) => panic!("expected a trigger"),
            })
            .collect();
        assert!(identities.contains(&user));
        assert_eq!(identities.contains(&internal), includes_internal);
        assert_eq!(identities.contains(&cloned), includes_clone);
        Ok(())
    }

    #[test]
    fn rule_changes_preserve_frozen_layers_and_reject_a_partial_alter() -> testresult::TestResult {
        let initial = schema_creation::postgres(
            "CREATE TABLE items (id integer);
             CREATE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING",
        )?;
        let name = FullName::with_schema("public", "items");
        let identity = RuleIdentity::new(&name, "audit");
        let parent = initial.freeze();
        let child = schema_creation::apply(
            schema_creation::child(parent.clone()),
            "ALTER TABLE items DISABLE RULE audit, ENABLE REPLICA RULE audit",
        )?;
        assert_eq!(
            parent.rule(&identity).unwrap().activation(),
            ActivationMode::Ordinary
        );
        assert_eq!(
            child.rule(&identity).unwrap().activation(),
            ActivationMode::Replica
        );
        let child = schema_creation::apply(
            child,
            "ALTER TABLE items ENABLE ALWAYS RULE audit, DISABLE RULE missing",
        )?;
        assert_eq!(
            child.rule(&identity).unwrap().activation(),
            ActivationMode::Replica
        );
        let table = child.get_table_impl(&name).unwrap();
        assert_eq!(table.alter_statements().len(), 1);
        assert_eq!(table.rules().identities(), &[identity]);
        Ok(())
    }

    #[test]
    fn column_validation_and_activation_share_statement_applicability() -> testresult::TestResult {
        let initial = schema_creation::postgres(
            "CREATE TABLE items (id integer);
             CREATE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING",
        )?;
        let name = FullName::with_schema("public", "items");
        let identity = RuleIdentity::new(&name, "audit");
        let context = schema_creation::apply(
            initial,
            "ALTER TABLE items DISABLE RULE audit, ALTER COLUMN id SET NOT NULL",
        )?;
        assert_eq!(
            context.rule(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        let context = schema_creation::apply(
            context,
            "ALTER TABLE items ALTER COLUMN id DROP NOT NULL, ENABLE RULE missing",
        )?;
        let table = context.get_table_impl(&name).unwrap();
        let column = table.get_column_def(&ColumnName::from("id")).unwrap();
        assert_eq!(column.is_not_null(), Some(true));
        assert_eq!(table.alter_statements().len(), 1);
        Ok(())
    }

    #[test]
    fn named_trigger_uses_exact_identity_and_retains_association() -> testresult::TestResult {
        let root = trigger::catalog(Dialect::postgres()).freeze();
        let initial = trigger::apply(
            "CREATE TRIGGER audit AFTER UPDATE ON items EXECUTE FUNCTION audit_fn()",
            trigger::layer(&root),
        )?;
        let child = schema_creation::apply(
            schema_creation::child(initial.into_context().freeze()),
            "ALTER TABLE items ENABLE ALWAYS TRIGGER audit",
        )?;
        let name = FullName::with_schema("public", "items");
        let trigger_name = FullName::with_schema("public", "audit");
        let identity = TriggerIdentity::postgres(&name, &trigger_name);
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Always
        );
        assert_eq!(
            child.get_table_impl(&name).unwrap().triggers().names(),
            &[trigger_name]
        );
        let child = schema_creation::apply(child, "ALTER TABLE items DISABLE TRIGGER USER")?;
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        Ok(())
    }
}
