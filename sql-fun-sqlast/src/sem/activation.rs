//! Resolved PostgreSQL trigger and rewrite-rule activation changes.

use crate::{
    ast::{AlterCommand, AlterOperation, AlterRelation, AlterRelationKind},
    catalog_objects::Table,
    context::{
        InternalTriggerIdentity, ParseContext, TriggerInventoryMember, TriggerInventoryScope,
    },
    names::{FullName, LocalName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, AnalysisProblem, Kind, RuleIdentity, SemAst,
        SourcePathWithSpan, TriggerIdentity,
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
    /// A generated member bound through its constraint.
    InternalTrigger(InternalTriggerIdentity),
    /// A resolved rewrite rule.
    Rule(RuleIdentity),
}

impl ActivationIdentity {
    /// A trigger activation effect.
    pub fn trigger(identity: &TriggerIdentity) -> Self {
        Self::Trigger(identity.clone())
    }

    /// An activation effect for a constraint-generated member.
    pub fn internal_trigger(identity: &InternalTriggerIdentity) -> Self {
        Self::InternalTrigger(identity.clone())
    }

    /// A rule activation effect.
    pub fn rule(identity: &RuleIdentity) -> Self {
        Self::Rule(identity.clone())
    }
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

impl ActivationOutcome {
    const fn resolved(identities: Vec<ActivationIdentity>) -> Self {
        Self::Resolved(identities)
    }

    const fn skipped() -> Self {
        Self::Skipped
    }

    const fn rejected() -> Self {
        Self::Rejected
    }

    const fn can_apply(&self) -> bool {
        matches!(self, Self::Resolved(_))
    }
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
        self.outcome.can_apply()
    }

    pub(super) fn from_ast(command: &AlterCommand) -> Option<Self> {
        let AlterCommand::Postgres(command) = command else {
            return None;
        };
        use self::{
            ActivationMode::{Always, Disabled, Ordinary, Replica},
            ActivationSelector::{AllTriggers, Rule, Trigger, UserTriggers},
        };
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
            outcome: ActivationOutcome::rejected(),
        })
    }

    pub(crate) fn resolve_foreign(
        &mut self,
        context: &mut impl ParseContext,
        name: &FullName,
    ) -> Result<(), AnalysisError> {
        self.outcome = self.resolve(context, name, false)?;
        Ok(())
    }
}
#[cfg(test)]
mod test_foreign_trigger_activation {
    use crate::{
        ast::Dialect,
        context::{ParseContext, TriggerInfoRead},
        names::FullName,
        sem::{ActivationMode, TriggerIdentity},
        test_helpers,
    };
    // Follow the same trigger across a frozen parent and a mutable catalog layer.
    #[test]
    fn foreign_trigger_follows_bound_target_across_layers() -> testresult::TestResult {
        use crate::{
            context::ForeignTableInfoRead, sem::PgBuiltInType, test_helpers::schema_postgres,
        };
        let mut base = test_helpers::trigger_catalog(Dialect::postgres());
        base.setup_type(PgBuiltInType::int4());
        let root = base.freeze();
        let mut context = test_helpers::trigger_layer(&root);
        for sql in [
            "CREATE FOREIGN DATA WRAPPER wrapper",
            "CREATE SERVER srv FOREIGN DATA WRAPPER wrapper",
            "CREATE FOREIGN TABLE remote_items (i int) SERVER srv",
        ] {
            context = schema_postgres(sql, context)?;
        }
        let initial = test_helpers::trigger_apply(
            "CREATE TRIGGER audit BEFORE UPDATE OF i ON remote_items EXECUTE FUNCTION audit_fn()",
            context,
        )?
        .into_context();
        let key = FullName::with_schema("public", "remote_items");
        let name = FullName::with_schema("public", "audit");
        let identity = TriggerIdentity::postgres(&key, &name);
        let table = initial.foreign_table(&key).unwrap();
        assert_eq!(table.triggers().names(), [name]);
        assert_eq!(
            initial
                .trigger(&identity)
                .unwrap()
                .identity()
                .foreign_table_id(),
            Some(table.id())
        );
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(initial.freeze()),
            "ALTER FOREIGN TABLE remote_items DISABLE TRIGGER audit",
        )?;
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        let child = test_helpers::apply(child, "ALTER TABLE remote_items ENABLE TRIGGER USER")?;
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Ordinary
        );
        let child = test_helpers::apply(
            child,
            "ALTER FOREIGN TABLE remote_items RENAME COLUMN i TO n",
        )?;
        assert_eq!(
            child.trigger(&identity).unwrap().events()[0].columns()[0]
                .name()
                .as_str(),
            "n"
        );
        let child = test_helpers::apply(
            child,
            "ALTER FOREIGN TABLE remote_items DROP COLUMN n CASCADE",
        )?;
        assert!(child.trigger(&identity).is_none());
        assert!(
            child
                .foreign_table(&key)
                .unwrap()
                .triggers()
                .names()
                .is_empty()
        );
        Ok(())
    }
}

struct ActivationSelection(Vec<ActivationIdentity>);

impl ActivationSelection {
    fn for_triggers(
        context: &impl ParseContext,
        relation: &FullName,
        recurse: bool,
        user_only: bool,
    ) -> Self {
        let mut selected = Vec::new();
        let scope = if user_only {
            TriggerInventoryScope::non_internal()
        } else {
            TriggerInventoryScope::complete()
        };
        for member in context.relation_activation_triggers(relation, scope) {
            if user_only && member.is_internal() {
                continue;
            }
            let identity = match &member {
                TriggerInventoryMember::Generated(generated) => {
                    selected.push(ActivationIdentity::internal_trigger(generated.identity()));
                    continue;
                }
                TriggerInventoryMember::Named(named) => named.identity(),
            };
            if recurse {
                selected.extend(
                    context
                        .partition_trigger_clones(identity)
                        .into_iter()
                        .map(|identity| ActivationIdentity::trigger(&identity)),
                );
            }
            selected.push(ActivationIdentity::trigger(identity));
        }
        Self(selected)
    }

    fn into_identities(self) -> Vec<ActivationIdentity> {
        self.0
    }
}

#[cfg(test)]
mod test_activation_selection {
    use crate::{
        context::TriggerInventoryMember,
        names::FullName,
        sem::{
            ActivationChange, ActivationIdentity, ActivationMode, ActivationOutcome,
            ActivationSelector, TriggerIdentity,
        },
        test_helpers::TestParseContext,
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
        context.setup_activation_triggers(
            &parent,
            &[
                TriggerInventoryMember::user_defined(&user),
                TriggerInventoryMember::named_internal(&internal),
            ],
        );
        context.setup_partition_trigger_clones(&user, std::slice::from_ref(&cloned));
        context.setup_partition_trigger_clones(&internal, &[]);

        let change = ActivationChange {
            selector: if user_only {
                ActivationSelector::UserTriggers
            } else {
                ActivationSelector::AllTriggers
            },
            mode: ActivationMode::Disabled,
            outcome: ActivationOutcome::rejected(),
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
                ActivationIdentity::InternalTrigger(_) | ActivationIdentity::Rule(_) => {
                    panic!("expected a trigger")
                }
            })
            .collect();
        assert!(identities.contains(&user));
        assert_eq!(identities.contains(&internal), includes_internal);
        assert_eq!(identities.contains(&cloned), includes_clone);
        Ok(())
    }
}

impl ActivationChange {
    fn resolve(
        &self,
        context: &mut impl ParseContext,
        relation: &FullName,
        recurse: bool,
    ) -> Result<ActivationOutcome, AnalysisError> {
        match &self.selector {
            ActivationSelector::Rule(name) => Self::resolve_rule(context, relation, name),
            ActivationSelector::Trigger(name) => {
                Self::resolve_trigger(context, relation, name, recurse)
            }
            ActivationSelector::AllTriggers | ActivationSelector::UserTriggers => {
                let user_only = matches!(self.selector, ActivationSelector::UserTriggers);
                let selection =
                    ActivationSelection::for_triggers(context, relation, recurse, user_only);
                Ok(ActivationOutcome::resolved(selection.into_identities()))
            }
        }
    }

    fn resolve_rule(
        context: &mut impl ParseContext,
        relation: &FullName,
        name: &str,
    ) -> Result<ActivationOutcome, AnalysisError> {
        let identity = RuleIdentity::new(relation, name).bind(context);
        if context.rule(&identity).is_none() {
            context.report_analysis_problem(AnalysisProblem::rule(&RuleProblem::missing(
                identity.diagnostic_identity(context),
            )))?;
            return Ok(ActivationOutcome::rejected());
        }
        Ok(ActivationOutcome::resolved(vec![ActivationIdentity::rule(
            &identity,
        )]))
    }

    fn resolve_trigger(
        context: &mut impl ParseContext,
        relation: &FullName,
        name: &str,
        recurse: bool,
    ) -> Result<ActivationOutcome, AnalysisError> {
        let name = FullName::new(
            &relation.catalog().cloned(),
            &relation.schema().cloned(),
            &LocalName::from(name),
        );
        let identity = TriggerIdentity::postgres(relation, &name).bind(context);
        let Some(identity) = context.named_activation_trigger(&identity) else {
            context.report_analysis_problem(AnalysisProblem::trigger(&TriggerProblem::missing(
                identity.diagnostic_identity(context),
            )))?;
            return Ok(ActivationOutcome::rejected());
        };
        let mut identities = vec![ActivationIdentity::trigger(&identity)];
        if recurse {
            identities.extend(
                context
                    .partition_trigger_clones(&identity)
                    .into_iter()
                    .map(|identity| ActivationIdentity::trigger(&identity)),
            );
        }
        Ok(ActivationOutcome::resolved(identities))
    }
}

#[cfg(test)]
mod test_resolve {
    use crate::{
        context::TriggerInventoryMember,
        names::FullName,
        sem::{
            ActivationChange, ActivationIdentity, ActivationMode, ActivationOutcome,
            ActivationSelector, TriggerIdentity,
        },
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    #[case::internal("internal", true)]
    #[case::absent("absent", false)]
    fn named_lookup_uses_complete_catalog_facts(
        #[case] name: &str,
        #[case] present: bool,
    ) -> testresult::TestResult {
        let relation = FullName::with_schema("public", "items");
        let internal =
            TriggerIdentity::postgres(&relation, &FullName::with_schema("public", "internal"));
        let mut context = TestParseContext::default();
        context.setup_activation_triggers(
            &relation,
            &[TriggerInventoryMember::named_internal(&internal)],
        );
        let change = ActivationChange {
            selector: ActivationSelector::Trigger(name.to_owned()),
            mode: ActivationMode::Disabled,
            outcome: ActivationOutcome::rejected(),
        };
        let outcome = change.resolve(&mut context, &relation, false)?;
        if present {
            assert!(matches!(outcome, ActivationOutcome::Resolved(ids)
                if matches!(ids.as_slice(), [ActivationIdentity::Trigger(id)] if id == &internal)));
        } else {
            assert!(matches!(outcome, ActivationOutcome::Rejected));
        }
        Ok(())
    }
}

impl ActivationChange {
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
        for change in changes {
            let Some(mut change) = change else {
                return AnalysisError::raise_unexpected_input("expected an activation pass");
            };
            change.outcome = match &target {
                Some(target) => {
                    let recurse = !ast.only()
                        && context
                            .get_table_impl(target.full_name())
                            .is_some_and(Table::is_partitioned);
                    change.resolve(context, target.full_name(), recurse)?
                }
                None if binding.is_none() && ast.if_exists() => ActivationOutcome::skipped(),
                None => ActivationOutcome::rejected(),
            };
            commands.push(AlterObjSubCommand::activation(change));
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
        ast::{Dialect, StatementNode},
        context::{ParseContext, RuleInfoRead, TableInfoRead, TriggerInfoRead},
        names::{ColumnName, FullName},
        sem::{ActivationMode, RuleIdentity, TriggerIdentity},
        test_helpers,
        test_helpers::ownership_statement,
    };

    #[test]
    fn rule_changes_preserve_frozen_layers_and_reject_a_partial_alter() -> testresult::TestResult {
        let initial = test_helpers::postgres(
            "CREATE TABLE items (id integer);
             CREATE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING",
        )?;
        let name = FullName::with_schema("public", "items");
        let identity = RuleIdentity::new(&name, "audit");
        let parent = initial.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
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
        let child = test_helpers::apply(
            child,
            "ALTER TABLE items ENABLE ALWAYS RULE audit, DISABLE RULE missing",
        )?;
        assert_eq!(
            child.rule(&identity).unwrap().activation(),
            ActivationMode::Replica
        );
        let table = child.get_table_impl(&name).unwrap();
        assert_eq!(table.alter_statements().len(), 1);
        assert_eq!(table.rules().identities(), &[identity.bind(&child)]);
        Ok(())
    }

    #[rstest::rstest]
    #[case("DISABLE RULE audit, ALTER COLUMN id SET NOT NULL")]
    #[case("ALTER COLUMN id SET NOT NULL, DISABLE RULE audit")]
    fn column_validation_and_activation_share_statement_applicability(
        #[case] subcommands: &str,
    ) -> testresult::TestResult {
        let initial = test_helpers::postgres(
            "CREATE TABLE items (id integer);
             CREATE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING",
        )?;
        let name = FullName::with_schema("public", "items");
        let identity = RuleIdentity::new(&name, "audit");
        let mut context =
            test_helpers::apply(initial, &format!("ALTER TABLE items {subcommands}"))?;
        assert_eq!(
            context.rule(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        let StatementNode::AlterRelation(syntax) = ownership_statement(
            "ALTER TABLE items ENABLE ALWAYS RULE audit, ALTER COLUMN id DROP NOT NULL, ENABLE RULE missing",
        )?
        else {
            panic!("expected ALTER TABLE");
        };
        let statement = test_helpers::analyze_alter(&mut context, &syntax)?;
        assert!(!context.discard_diagnostics().is_empty());
        assert!(context.problems().is_empty());
        assert!(
            statement
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = statement.apply_relation_alter(context)?;
        assert_eq!(
            context.rule(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        let table = context.get_table_impl(&name).unwrap();
        let column = table.get_column_def(&ColumnName::from("id")).unwrap();
        assert_eq!(column.is_not_null(), Some(true));
        assert_eq!(table.alter_statements().len(), 1);
        Ok(())
    }

    #[test]
    fn rule_replacement_preserves_mode_and_recreation_restores_ordinary() -> testresult::TestResult
    {
        let initial = test_helpers::postgres(
            "CREATE TABLE items (id integer);
             CREATE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING;
             ALTER TABLE items DISABLE RULE audit;
             CREATE OR REPLACE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING",
        )?;
        let identity = RuleIdentity::new(&FullName::with_schema("public", "items"), "audit");
        assert_eq!(
            initial.rule(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        let recreated = test_helpers::apply(
            initial,
            "DROP RULE audit ON items; CREATE RULE audit AS ON INSERT TO items DO INSTEAD NOTHING",
        )?;
        assert_eq!(
            recreated.rule(&identity).unwrap().activation(),
            ActivationMode::Ordinary
        );
        Ok(())
    }

    #[test]
    fn generated_looking_constraint_trigger_is_user_defined() -> testresult::TestResult {
        let root = test_helpers::trigger_catalog(Dialect::postgres()).freeze();
        let context = test_helpers::trigger_apply(
            r#"CREATE CONSTRAINT TRIGGER "RI_ConstraintTrigger_c_1" AFTER UPDATE ON items
               FOR EACH ROW EXECUTE FUNCTION audit_fn()"#,
            test_helpers::trigger_layer(&root),
        )?
        .into_context();
        let id = TriggerIdentity::postgres(
            &FullName::with_schema("public", "items"),
            &FullName::with_schema("public", "RI_ConstraintTrigger_c_1"),
        );
        let context = test_helpers::apply(
            test_helpers::schema_creation_child(context.freeze()),
            "ALTER TABLE items DISABLE TRIGGER USER",
        )?;
        assert_eq!(
            context.trigger(&id).unwrap().activation(),
            ActivationMode::Disabled
        );
        let context = test_helpers::apply(
            context,
            r#"ALTER TABLE items ENABLE ALWAYS TRIGGER "RI_ConstraintTrigger_c_1""#,
        )?;
        assert_eq!(
            context.trigger(&id).unwrap().activation(),
            ActivationMode::Always
        );
        Ok(())
    }

    #[test]
    fn named_trigger_uses_exact_identity_and_retains_association() -> testresult::TestResult {
        let root = test_helpers::trigger_catalog(Dialect::postgres()).freeze();
        let initial = test_helpers::trigger_apply(
            "CREATE TRIGGER audit AFTER UPDATE ON items EXECUTE FUNCTION audit_fn()",
            test_helpers::trigger_layer(&root),
        )?;
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(initial.into_context().freeze()),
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
        let child = test_helpers::apply(child, "ALTER TABLE items DISABLE TRIGGER USER")?;
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Disabled
        );
        let child = test_helpers::trigger_apply(
            "CREATE OR REPLACE TRIGGER audit AFTER UPDATE ON items EXECUTE FUNCTION audit_fn()",
            child,
        )?
        .into_context();
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Ordinary
        );
        let child = test_helpers::apply(
            child,
            "ALTER TABLE items DISABLE TRIGGER audit; DROP TRIGGER audit ON items",
        )?;
        let child = test_helpers::trigger_apply(
            "CREATE TRIGGER audit AFTER UPDATE ON items EXECUTE FUNCTION audit_fn()",
            child,
        )?
        .into_context();
        assert_eq!(
            child.trigger(&identity).unwrap().activation(),
            ActivationMode::Ordinary
        );
        Ok(())
    }
}
