//! PostgreSQL constraint-change analysis.

use sql_fun_core::{PostgresVersion, analysis_problem::AlterConstraintReason};

use crate::{
    ast::{
        AlterCommand as AstAlterCommand, AlterRelation as AstAlterRelation, Deferrability,
        ddl::{AlterDefinition, AlterOperation, PostgresAlterCommand},
    },
    context::{
        ParseContext,
        dependency::{ConstraintDropAnalysis, DependencyIdentity, DependencyRegistration},
    },
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterObjSubCommand, AlterTable, AnalysisError, AnalysisProblem, ColumnAttributeAction,
        ColumnConstraint, ColumnConstraintTrait, ColumnDefinition, Constraint, CreateTable, SemAst,
        SourcePathWithSpan, problem::AlterColumnProblem, traversal::SemanticVisitor,
    },
};

/// An ALTER TABLE constraint operation and its completed local analysis.
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct AlterConstraint {
    name: String,
    table: Option<TableName>,
    action: ConstraintAction,
    target: ConstraintTarget,
    columns: Vec<ColumnDefinition>,
    owned_index: Option<FullName>,
    #[getter(skip)]
    dependency_removals: Vec<DependencyRegistration>,
    #[getter(copy)]
    only: bool,
    #[getter(copy)]
    relation_if_exists: bool,
    #[getter(copy)]
    outcome: ConstraintChangeOutcome,
}

/// Requested behavior for the named constraint.
#[derive(Debug, Clone)]
pub enum ConstraintAction {
    /// Set deferrability, or retain it when PostgreSQL 18 receives no attributes.
    Alter(Option<Deferrability>),
    /// Validate the existing constraint.
    Validate,
    /// Remove the constraint according to the requested DROP options.
    Drop(DropConstraintOptions),
}

/// Options on DROP CONSTRAINT.
#[derive(Debug, Clone)]
pub struct DropConstraintOptions {
    if_exists: bool,
    cascade: bool,
}

impl DropConstraintOptions {
    /// Whether a missing constraint is permitted.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// Whether dependent objects are removed as well.
    pub const fn cascade(&self) -> bool {
        self.cascade
    }
}

/// Completed lookup of the constraint declaration.
#[derive(Debug, Clone)]
pub enum ConstraintTarget {
    /// Constraint retained in the table constraint collection.
    Table(Box<Constraint>),
    /// Constraint declared inside a column definition.
    Inline(Box<ColumnConstraint>),
    /// The relation lookup failed or was skipped by ALTER TABLE IF EXISTS.
    NoTable,
    /// The target table has no matching retained constraint.
    Missing,
    /// More than one retained declaration matches.
    Ambiguous,
}

/// Local outcome available before schema-catalog application.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ConstraintChangeOutcome {
    /// The operation passed local validation.
    Valid,
    /// Conditional miss or an operation that would not change the constraint.
    NoOp,
    /// The operation failed local validation.
    Rejected,
}

fn is_postgres18_or_later(context: &impl ParseContext) -> bool {
    context
        .metadata()
        .engine_version()
        .as_ref()
        .is_some_and(|version| {
            version
                .to_string()
                .parse::<PostgresVersion>()
                .is_ok_and(|version| version.major() >= 18)
        })
}

impl ConstraintAction {
    /// Remove a constraint with the given existence and dependency options.
    pub const fn drop_constraint(if_exists: bool, cascade: bool) -> Self {
        Self::Drop(DropConstraintOptions { if_exists, cascade })
    }

    fn from_ast<'ast>(
        command: &'ast PostgresAlterCommand,
        context: &impl ParseContext,
    ) -> Result<(&'ast str, Self), AnalysisError> {
        let action = match command.operation() {
            AlterOperation::AlterConstraint => {
                let AlterDefinition::ConstraintFlags(flags) = command.definition() else {
                    return AnalysisError::raise_unexpected_input("ALTER CONSTRAINT flags");
                };
                if flags.enforced().is_some() || flags.no_inherit().is_some() {
                    todo!("ALTER CONSTRAINT enforcement/inheritance (#887)");
                }
                let deferrability = if let Some((deferrable, deferred)) = flags.deferrability() {
                    Some(Deferrability::new(deferrable, deferred))
                } else if is_postgres18_or_later(context) {
                    None
                } else {
                    Some(Deferrability::new(false, false))
                };
                (flags.name().as_str(), Self::Alter(deferrability))
            }
            AlterOperation::ValidateConstraint => (command.name().as_str(), Self::Validate),
            AlterOperation::DropConstraint => (
                command.name().as_str(),
                Self::drop_constraint(command.missing_ok(), command.cascade()),
            ),
            _ => return AnalysisError::raise_unexpected_input("constraint change"),
        };
        Ok(action)
    }
}

impl ConstraintTarget {
    fn lookup(table: &CreateTable, name: &str, context: &impl ParseContext) -> Self {
        let postgres18 = is_postgres18_or_later(context);
        let table_constraint = table
            .constraint(name)
            .filter(|constraint| postgres18 || !matches!(constraint, Constraint::NotNull(..)));
        let mut inline = table
            .named_inline_constraints(name)
            .filter(|constraint| postgres18 || constraint.as_nullability().is_none());
        match (table_constraint, inline.next(), inline.next()) {
            (Some(constraint), None, _) => Self::Table(Box::new(constraint.clone())),
            (None, Some(constraint), None) => Self::Inline(Box::new(constraint.clone())),
            (None, None, _) => Self::Missing,
            _ => Self::Ambiguous,
        }
    }

    fn not_null_column(&self) -> Option<&ColumnName> {
        match self {
            Self::Table(constraint) => match constraint.as_ref() {
                Constraint::NotNull(value, _) => Some(value.column_name()),
                _ => None,
            },
            Self::Inline(constraint) => {
                constraint.as_nullability().map(|value| value.column_name())
            }
            _ => None,
        }
    }

    fn validation_state(&self) -> Option<(bool, bool)> {
        match self {
            Self::Table(constraint) => match constraint.as_ref() {
                Constraint::Check(check) => {
                    Some((check.enforced() != Some(false), check.validated()))
                }
                Constraint::NotNull(value, _) => Some((true, value.is_validated())),
                Constraint::Foreign(key) => Some((
                    true,
                    key.validity().is_none_or(|value| !value.skips_validation()),
                )),
                _ => None,
            },
            Self::Inline(constraint) => {
                if let Some(check) = constraint.as_check() {
                    let enforced = check.enforced() != Some(false);
                    Some((enforced, enforced))
                } else if let Some(key) = constraint.as_foreign_key() {
                    Some((true, key.is_validated()))
                } else {
                    constraint
                        .as_nullability()
                        .map(|value| (true, value.is_validated()))
                }
            }
            _ => None,
        }
    }

    fn foreign_key_deferrability(&self) -> Option<Option<&Deferrability>> {
        match self {
            Self::Table(constraint) => constraint.as_foreign_key().map(|key| key.deferrability()),
            Self::Inline(constraint) => constraint.as_foreign_key().map(|key| key.deferrability()),
            _ => None,
        }
    }

    fn column_names(&self) -> Vec<ColumnName> {
        match self {
            Self::Inline(value) => vec![value.column_name().clone()],
            Self::Table(constraint) => {
                if let Constraint::NotNull(value, _) = constraint.as_ref() {
                    vec![value.column_name().clone()]
                } else if let Some(key) = constraint.as_foreign_key() {
                    key.source_columns().to_vec()
                } else {
                    constraint.unique_key_columns()
                }
            }
            _ => Vec::new(),
        }
    }

    fn owned_index(
        &self,
        table: &TableName,
        context: &impl ParseContext,
    ) -> Result<Option<FullName>, AnalysisError> {
        if let Self::Table(constraint) = self
            && matches!(
                constraint.as_ref(),
                Constraint::PrimaryKey(_) | Constraint::Unique(_)
            )
            && let Some(change) = constraint.implicit_changes()?.into_iter().next()
        {
            let index = change.into_index().with_table_identity(table.full_name());
            return Ok(context
                .get_index_impl(index.name())
                .map(|index| index.name().clone()));
        }
        Ok(None)
    }
}

impl AlterConstraint {
    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(table) = &self.table {
            for column in &self.columns {
                if let Some(name) = column.name() {
                    visitor.schema_column(table.full_name(), false, name)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn is_ast_relation(ast: &AstAlterRelation) -> bool {
        ast.commands()
            .iter()
            .any(|command| Self::ast_command(command).is_some())
    }

    pub(crate) fn from_ast_command(
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
        requested: &TableName,
    ) -> Result<Option<AlterObjSubCommand>, AnalysisError> {
        if !Self::is_operation(command.operation()) {
            return Ok(None);
        }
        let table = context.resolve_table_name(requested);
        let mut definition = if let Some(table) = &table {
            context.get_table_impl(table.full_name()).cloned()
        } else {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(requested))?;
            None
        };
        let change = Self::resolve_staged(
            command,
            context,
            table.as_ref(),
            &mut definition,
            false,
            &mut ConstraintDropAnalysis::default(),
        )?;
        Ok(Some(AlterObjSubCommand::ChangeConstraint(Box::new(change))))
    }

    const fn is_operation(operation: AlterOperation) -> bool {
        matches!(
            operation,
            AlterOperation::AlterConstraint
                | AlterOperation::ValidateConstraint
                | AlterOperation::DropConstraint
        )
    }

    pub(crate) fn ast_command(ast: &AstAlterCommand) -> Option<&PostgresAlterCommand> {
        if let AstAlterCommand::Postgres(command) = ast
            && Self::is_operation(command.operation())
        {
            Some(command)
        } else {
            None
        }
    }

    pub(crate) fn analyze_relation(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("ALTER constraint source span");
        };
        let requested = TableName::from(FullName::from_ast_name(ast.name())?);
        let table = context.resolve_table_name(&requested);
        let mut definition = if let Some(table) = &table {
            context.get_table_impl(table.full_name()).cloned()
        } else {
            None
        };
        let skipped = table.is_none()
            && ast.if_exists()
            && context
                .resolve_relation_name(requested.full_name())
                .is_none();
        if table.is_none() && !skipped {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(&requested))?;
        }
        let mut commands = Vec::new();
        let mut drops = ConstraintDropAnalysis::default();
        let mut ordered: Vec<_> = ast.commands().iter().collect();
        ordered.sort_by_key(|command| {
            Self::ast_command(command).map_or_else(
                || ColumnAttributeAction::phase_from_ast_command(command).unwrap_or(2),
                |command| match command.operation() {
                    AlterOperation::DropConstraint => 0,
                    AlterOperation::ValidateConstraint => 3,
                    _ => 2,
                },
            )
        });
        for command in ordered {
            if let Some(command) = Self::ast_command(command) {
                let change = Self::resolve_staged(
                    command,
                    context,
                    table.as_ref(),
                    &mut definition,
                    skipped,
                    &mut drops,
                )?
                .with_relation_options(ast);
                commands.push(AlterObjSubCommand::ChangeConstraint(Box::new(change)));
            } else if ColumnAttributeAction::phase_from_ast_command(command).is_some() {
                commands.push(AlterObjSubCommand::from_ast_column_attribute(
                    command,
                    context,
                    table.as_ref().unwrap_or(&requested),
                    &mut definition,
                    skipped,
                )?);
            } else {
                commands.push(AlterObjSubCommand::from_ast(
                    command,
                    context,
                    table.as_ref().unwrap_or(&requested),
                )?);
            }
        }
        Ok(SemAst::alter_table(&AlterTable::resolved_commands(
            &requested,
            table.as_ref(),
            &commands,
            source,
        )))
    }

    pub(crate) fn with_relation_options(mut self, ast: &AstAlterRelation) -> Self {
        self.only = ast.only();
        self.relation_if_exists = ast.if_exists();
        self
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }

    pub(crate) fn resolve_staged(
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
        table: Option<&TableName>,
        definition: &mut Option<CreateTable>,
        skipped: bool,
        drops: &mut ConstraintDropAnalysis,
    ) -> Result<Self, AnalysisError> {
        let mut change = Self::resolve(command, context, table, definition.as_ref(), skipped)?;
        if let ConstraintAction::Drop(options) = change.action()
            && change.outcome == ConstraintChangeOutcome::Valid
            && let Some(table) = table
        {
            let identity =
                DependencyIdentity::Constraint(table.full_name().clone(), change.name.clone());
            let Some(removals) = drops.resolve(context, identity, options.cascade()) else {
                context.report_analysis_problem(AnalysisProblem::AlterConstraintInvalid(
                    change.name.clone(),
                    AlterConstraintReason::DependentObjects,
                ))?;
                change.outcome = ConstraintChangeOutcome::Rejected;
                return Ok(change);
            };
            if let Some(definition) = definition {
                for edge in &removals {
                    if let DependencyIdentity::Constraint(owner, name) = edge.dependent()
                        && owner == table.full_name()
                    {
                        let target = ConstraintTarget::lookup(definition, name, context);
                        definition.remove_constraint(name, &target);
                    }
                }
            }
            change.dependency_removals = removals;
        }
        if let Some(definition) = definition {
            definition.apply_constraint_change(&change);
        }
        Ok(change)
    }

    fn resolve(
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
        table: Option<&TableName>,
        definition: Option<&CreateTable>,
        skipped: bool,
    ) -> Result<Self, AnalysisError> {
        let (name, action) = ConstraintAction::from_ast(command, context)?;
        let target = if let Some(definition) = definition {
            ConstraintTarget::lookup(definition, name, context)
        } else {
            ConstraintTarget::NoTable
        };
        let mut outcome = Self::validate(context, name, &target, &action, skipped)?;
        if let ConstraintAction::Drop(_) = action
            && let (Some(table), Some(definition), Some(column)) =
                (table, definition, target.not_null_column())
        {
            let problem = if definition.primary_key_columns().contains(&column) {
                Some(AlterColumnProblem::primary_key())
            } else if definition
                .get_column_def(column)
                .is_some_and(ColumnDefinition::has_identity)
            {
                Some(AlterColumnProblem::identity())
            } else if definition
                .replica_identity()
                .requires_not_null(column, context)
            {
                Some(AlterColumnProblem::replica_identity())
            } else {
                None
            };
            if let Some(problem) = problem {
                context.report_analysis_problem(AnalysisProblem::alter_column(
                    table, column, &problem,
                ))?;
                outcome = ConstraintChangeOutcome::Rejected;
            }
        }
        let columns = if let Some(definition) = definition {
            target
                .column_names()
                .iter()
                .filter_map(|name| definition.get_column_def(name).cloned())
                .collect()
        } else {
            Vec::new()
        };
        let owned_index = if let Some(table) = table {
            target.owned_index(table, context)?
        } else {
            None
        };
        Ok(Self {
            name: name.to_owned(),
            table: table.cloned(),
            action,
            target,
            columns,
            owned_index,
            dependency_removals: Vec::new(),
            only: false,
            relation_if_exists: false,
            outcome,
        })
    }

    fn validate(
        context: &mut impl ParseContext,
        name: &str,
        target: &ConstraintTarget,
        action: &ConstraintAction,
        skipped: bool,
    ) -> Result<ConstraintChangeOutcome, AnalysisError> {
        use ConstraintChangeOutcome::{NoOp, Rejected, Valid};
        match target {
            ConstraintTarget::NoTable => return Ok(if skipped { NoOp } else { Rejected }),
            ConstraintTarget::Missing
                if matches!(
                    action,
                    ConstraintAction::Drop(options) if options.if_exists()
                ) =>
            {
                return Ok(NoOp);
            }
            ConstraintTarget::Missing => {
                context.report_analysis_problem(AnalysisProblem::AlterConstraintNotFound(
                    name.to_owned(),
                ))?;
                return Ok(Rejected);
            }
            ConstraintTarget::Ambiguous => {
                context.report_analysis_problem(AnalysisProblem::AlterConstraintAmbiguous(
                    name.to_owned(),
                ))?;
                return Ok(Rejected);
            }
            _ => {}
        }
        let reason = match action {
            ConstraintAction::Drop(_) => return Ok(Valid),
            ConstraintAction::Alter(None) => return Ok(NoOp),
            ConstraintAction::Alter(Some(deferrability)) => {
                if let Some(current) = target.foreign_key_deferrability() {
                    let current = current
                        .cloned()
                        .unwrap_or_else(|| Deferrability::new(false, false));
                    return Ok(if &current == deferrability {
                        NoOp
                    } else {
                        Valid
                    });
                }
                AlterConstraintReason::Deferrability
            }
            ConstraintAction::Validate => match target.validation_state() {
                Some((false, _)) => AlterConstraintReason::NotEnforced,
                Some((true, true)) => return Ok(NoOp),
                Some((true, false)) => return Ok(Valid),
                None => AlterConstraintReason::ValidationKind,
            },
        };
        context.report_analysis_problem(AnalysisProblem::AlterConstraintInvalid(
            name.to_owned(),
            reason,
        ))?;
        Ok(Rejected)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::Dialect,
        context::TableInfoRead,
        names::FullName,
        parse_statements,
        sem::{
            AlterObjSubCommand, AlterTable, ConstraintAction, ConstraintChangeOutcome,
            ConstraintTarget,
        },
        test_helpers::foreign_keys as fk,
    };

    #[test]
    fn inline_fk_retains_deferrability_and_drop_retains_index_without_applying()
    -> testresult::TestResult {
        let context = fk::apply(
            fk::parents(),
            "CREATE TABLE a.child (id integer CONSTRAINT child_fk REFERENCES a.parent(id) DEFERRABLE INITIALLY DEFERRED)",
        );
        let statement = parse_statements(
            "ALTER TABLE a.child ALTER CONSTRAINT child_fk",
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let analyzed = AlterTable::analyze(&statement, context)?;
        let alter = analyzed.ast().alter_table_statement().unwrap();
        let AlterObjSubCommand::ChangeConstraint(change) = &alter.commands()[0] else {
            panic!("expected constraint change");
        };
        assert_eq!(change.table().as_ref(), Some(&fk::name("a", "child")));
        assert!(matches!(change.target(), ConstraintTarget::Inline(_)));
        let ConstraintAction::Alter(Some(deferrability)) = change.action() else {
            panic!("expected effective deferrability");
        };
        assert!(!deferrability.is_deferrable());
        assert!(!deferrability.is_initially_deferred());
        assert_eq!(change.outcome(), ConstraintChangeOutcome::Valid);
        assert_eq!(change.columns().len(), 1);

        let context = analyzed.into_context();
        let statement = parse_statements(
            "ALTER TABLE a.parent DROP CONSTRAINT parent_pk CASCADE",
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let analyzed = AlterTable::analyze(&statement, context)?;
        let alter = analyzed.ast().alter_table_statement().unwrap();
        assert!(!alter.requires_application_validation());
        let AlterObjSubCommand::ChangeConstraint(change) = &alter.commands()[0] else {
            panic!("expected constraint change");
        };
        assert_eq!(
            change.owned_index().as_ref(),
            Some(&FullName::with_schema("a", "parent_pk"))
        );
        assert!(matches!(
            change.action(),
            ConstraintAction::Drop(options) if options.cascade()
        ));
        let context = analyzed.into_context();
        let parent_name = FullName::with_schema("a", "parent");
        let parent = context.get_table_impl(&parent_name).unwrap();
        assert!(parent.constraint("parent_pk").is_some());
        assert!(parent.alter_statements().is_empty());

        let context = fk::apply(
            context,
            "ALTER TABLE a.parent DROP CONSTRAINT parent_pk CASCADE",
        );
        let parent = context.get_table_impl(&parent_name).unwrap();
        assert!(parent.constraint("parent_pk").is_none());
        assert_eq!(parent.alter_statements().len(), 1);
        Ok(())
    }

    #[test]
    fn successive_constraint_changes_keep_history_and_ignore_noops() -> testresult::TestResult {
        let name = FullName::with_schema("a", "child");
        let context = fk::apply(
            fk::parents(),
            "CREATE TABLE a.child (id integer CONSTRAINT child_fk REFERENCES a.parent(id))",
        );
        let context = fk::apply(
            context,
            "ALTER TABLE a.child ALTER CONSTRAINT child_fk DEFERRABLE INITIALLY DEFERRED",
        );
        let context = fk::apply(context, "ALTER TABLE a.child VALIDATE CONSTRAINT child_fk");
        let context = fk::apply(context, "ALTER TABLE a.child DROP CONSTRAINT child_fk");
        let context = fk::apply(
            context,
            "ALTER TABLE a.child DROP CONSTRAINT IF EXISTS child_fk",
        );
        let table = context.get_table_impl(&name).unwrap();
        assert!(table.named_inline_constraints("child_fk").next().is_none());
        let [alter, drop] = table.alter_statements() else {
            panic!("expected only state-changing statements in history");
        };
        let AlterObjSubCommand::ChangeConstraint(change) = &alter.commands()[0] else {
            panic!("expected ALTER CONSTRAINT");
        };
        assert!(
            matches!(change.action(), ConstraintAction::Alter(Some(flags)) if flags.is_initially_deferred())
        );
        let AlterObjSubCommand::ChangeConstraint(change) = &drop.commands()[0] else {
            panic!("expected DROP CONSTRAINT");
        };
        let ConstraintTarget::Inline(target) = change.target() else {
            panic!("expected inline foreign key");
        };
        assert!(
            target
                .as_foreign_key()
                .unwrap()
                .deferrability()
                .unwrap()
                .is_initially_deferred()
        );
        Ok(())
    }
}
