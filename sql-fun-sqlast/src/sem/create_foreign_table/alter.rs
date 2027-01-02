//! PostgreSQL foreign table actions and staged catalog changes.
mod problem;
pub use self::problem::{ForeignAlterProblem, ForeignOperation};
use crate::{
    ast::{
        AlterCommand, AlterDefinition, AlterOperation, AlterRelation, AlterRelationKind, FdwOption,
        GenericAction, GenericOption, PostgresAlterCommand, TableConstraint as AstConstraint,
    },
    catalog_objects::ForeignTable,
    context::{
        ParseContext,
        dependency::{DependencyDropAnalysis, DependencyIdentity, DependencyRegistration},
    },
    names::{ColumnName, FullName, SchemaName, TableName},
    sem::{
        ActivationChange, ActivationSelector, AlterColumnAttributes, AlterColumnType,
        AlterObjSubCommand, AnalysisError, AnalysisProblem, CheckConstraint, ColumnAttributeAction,
        ColumnDefinition, ColumnDrop, ColumnRename, DefaultColumnConstraint, DescendantChange,
        ForeignTableId, GeneratedColumnConstraint, InheritanceChange, Kind, OwnerSpecification,
        RelationAlteration, ScalarAnalysisContext, SemScalarExpr, SemanticVisitor, TypeStorage,
        create_foreign_table::{DestinationRow, ForeignChecks},
        relation_alteration::AlterPass,
        search_path::{expand_relation_search_path, postgres_creation_schema},
    },
};
use ::sql_fun_core::IVec;
use std::borrow::Cow;

// Local state for resolving one ALTER against the visible catalog object.
struct ForeignAlterAnalysis {
    table: ForeignTable,
    source_name: FullName,
}

impl ForeignAlterAnalysis {
    fn reject<T>(
        &self,
        context: &mut impl ParseContext,
        reason: ForeignAlterProblem,
    ) -> Result<Option<T>, AnalysisError> {
        report_and_reject(context, &self.source_name, reason)
    }

    const fn id(&self) -> ForeignTableId {
        self.table.id()
    }

    fn partition_parent(&self) -> Option<&DependencyIdentity> {
        self.table.partition_parent()
    }
}

/// One bound foreign-table option operation, scoped to the table or a column.
#[derive(Clone, Debug)]
pub enum ForeignOptionChange {
    /// Introduce an option.
    Add(Option<ColumnName>, FdwOption),
    /// Replace the option at its resolved declaration position.
    Set(Option<ColumnName>, FdwOption, usize),
    /// Remove the named option at its resolved declaration position.
    Drop(Option<ColumnName>, String, usize),
}

enum ForeignOptionRequest {
    Add(Option<ColumnName>, FdwOption),
    Set(Option<ColumnName>, FdwOption),
    Drop(Option<ColumnName>, String),
}

impl ForeignOptionRequest {
    fn from_option(
        column: Option<ColumnName>,
        option: &GenericOption,
        table: &ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        if matches!(option.action(), GenericAction::Drop) {
            return Ok(Some(Self::Drop(column, option.name().to_owned())));
        }
        let Some(value) = option.fdw_option() else {
            return table.reject(context, ForeignAlterProblem::option_value(option.name()));
        };
        Ok(Some(match option.action() {
            GenericAction::Add | GenericAction::Unspecified => Self::Add(column, value),
            GenericAction::Set => Self::Set(column, value),
            GenericAction::Drop => unreachable!(),
        }))
    }
}

impl ForeignAlterAnalysis {
    fn stage_option(
        &mut self,
        request: ForeignOptionRequest,
        context: &mut impl ParseContext,
    ) -> Result<Option<ForeignOptionChange>, AnalysisError> {
        let (column, name) = match &request {
            ForeignOptionRequest::Add(column, value) | ForeignOptionRequest::Set(column, value) => {
                (column.clone(), value.name().to_owned())
            }
            ForeignOptionRequest::Drop(column, name) => (column.clone(), name.clone()),
        };
        if let Some(column) = &column
            && self.table.columns().get_column_def(column).is_none()
        {
            return self.reject(context, ForeignAlterProblem::missing_column(column));
        }
        let position = self.table.option_position(column.as_ref(), &name);
        let change = match (request, position) {
            (ForeignOptionRequest::Add(column, value), None) => {
                ForeignOptionChange::Add(column, value)
            }
            (ForeignOptionRequest::Add(..), Some(_)) => {
                return self.reject(context, ForeignAlterProblem::duplicate_option(&name));
            }
            (ForeignOptionRequest::Set(column, value), Some(position)) => {
                ForeignOptionChange::Set(column, value, position)
            }
            (ForeignOptionRequest::Drop(column, name), Some(position)) => {
                ForeignOptionChange::Drop(column, name, position)
            }
            (_, None) => return self.reject(context, ForeignAlterProblem::missing_option(&name)),
        };
        self.table.apply_option_change(&change);
        Ok(Some(change))
    }
}

impl ForeignAlterAnalysis {
    fn exclude_required_children(&mut self, previous: &ForeignTable, actions: &mut ForeignActions) {
        for action in &mut actions.0 {
            if let ForeignAction::Nullability(key, true, exclude_children) = action
                && previous
                    .columns()
                    .get_column_def(key)
                    .is_some_and(|column| column.is_not_null() != Some(true))
                && self.table.exclude_required_children(key)
            {
                *exclude_children = true;
            }
        }
    }
}

/// An analyzed operation in source order.
#[derive(Clone, Debug)]
pub enum ForeignAction {
    /// Parent added by INHERIT.
    Attach(DependencyIdentity),
    /// Parent removed by NO INHERIT.
    Detach(DependencyIdentity),
    /// New CHECK with bound expression.
    Check(Box<CheckConstraint>),
    /// Validated CHECK.
    Validate(String),
    /// Removed CHECK.
    DropCheck(String),
    /// Bound trigger membership and requested mode.
    Activation(ActivationChange),
    /// Resolved owner assignment.
    Owner(OwnerSpecification),
    /// Declared and resolved column, foreign options, and analyzed inline checks.
    Add(
        Box<ColumnDefinition>,
        Box<ColumnDefinition>,
        Vec<FdwOption>,
        Vec<CheckConstraint>,
    ),
    /// Removed column.
    Drop(Vec<ColumnName>, Vec<DependencyRegistration>),
    /// Previous and destination names for RENAME or SET SCHEMA.
    Move(FullName, FullName),
    /// Column name change.
    Rename(Box<ColumnRename>),
    /// Analyzed change to a column type.
    Type(Box<AlterColumnType>),
    /// A replacement default or DROP DEFAULT.
    Default(ColumnName, Option<Box<DefaultColumnConstraint>>),
    /// Analyzed column attribute operation.
    Setting(Box<AlterObjSubCommand>),
    /// Resolved column storage, or the type default when absent.
    Storage(ColumnName, Option<TypeStorage>),
    /// Replacement generation expression.
    Generation(ColumnName, Box<GeneratedColumnConstraint>),
    /// Conditional constraint drop that found no matching constraint.
    SkipConstraint(String),
    /// Changed enforcement state.
    Enforcement(String, bool),
    /// Required or optional column, and whether children are excluded.
    Nullability(ColumnName, bool, bool),
    /// Wrapper options in declaration order.
    Options(Vec<ForeignOptionChange>),
    /// Conditional column action that did not apply.
    Skip(ColumnName),
}

/// Bound actions in SQL source order, after PostgreSQL pass ordering.
#[derive(Clone, Debug)]
pub struct ForeignActions(
    IVec<ForeignAction>,
    Vec<DescendantChange>,
    IVec<ForeignApplyStep>,
);

#[derive(Clone, Debug)]
enum ForeignApplyStep {
    Declare(usize),
    Apply(usize),
}

pub(crate) enum ForeignActionStep<'a> {
    Declare(&'a ColumnDefinition, &'a [FdwOption]),
    Apply(&'a ForeignAction),
}

enum PendingForeignCommand<'a> {
    Command(&'a AlterCommand),
    AddColumn(&'a PostgresAlterCommand, Box<ColumnDefinition>),
}

enum ForeignColumnDeclaration {
    Skipped(ForeignAction),
    Declared(ColumnDefinition),
}

impl ForeignActions {
    pub(crate) fn has_inheritance(
        &self,
        target: &ForeignTableTarget,
        context: &impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let Some(table) = context.foreign_table(target.name()) else {
            return AnalysisError::raise_unexpected_none("bound foreign table");
        };
        let mut parent_count = table.parents().len();
        for step in &self.2 {
            if let ForeignApplyStep::Apply(index) = step {
                match &self.0[*index] {
                    ForeignAction::Attach(_) => parent_count += 1,
                    ForeignAction::Detach(_) => parent_count -= 1,
                    _ => {}
                }
            }
        }
        Ok(parent_count != 0
            || !context
                .inheritance_children(&DependencyIdentity::foreign_table(target.id()))
                .is_empty())
    }

    pub(crate) fn visit_steps(
        &self,
        mut visit: impl FnMut(ForeignActionStep<'_>) -> Result<(), AnalysisError>,
    ) -> Result<(), AnalysisError> {
        for step in &self.2 {
            match step {
                ForeignApplyStep::Declare(index) => {
                    let ForeignAction::Add(declaration, _, options, _) = &self.0[*index] else {
                        unreachable!("declared foreign column action");
                    };
                    visit(ForeignActionStep::Declare(declaration, options))?;
                }
                ForeignApplyStep::Apply(index) => visit(ForeignActionStep::Apply(&self.0[*index]))?,
            }
        }
        Ok(())
    }

    pub(crate) fn visit_excluded_columns(
        &self,
        mut visit: impl FnMut(&ColumnName) -> Result<(), AnalysisError>,
    ) -> Result<(), AnalysisError> {
        for action in &self.0 {
            if let ForeignAction::Nullability(name, true, true) = action {
                visit(name)?;
            }
        }
        Ok(())
    }
    pub(crate) const fn descendants_mut(&mut self) -> &mut Vec<DescendantChange> {
        &mut self.1
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, ForeignAction> {
        self.0.iter()
    }
    pub(crate) fn descendants(&self) -> &[DescendantChange] {
        &self.1
    }

    fn bind_new_expressions(&mut self, table: &ForeignTable) -> Result<(), AnalysisError> {
        let rename = self.column_rename().cloned();
        let mut row =
            DestinationRow::new(table.id(), table.name(), table.columns(), rename.as_ref());
        let mut actions = self.0.iter_mut().collect::<Vec<_>>();
        for step in &self.2 {
            Self::bind_step_expressions(step, &mut actions, &mut row)?;
        }
        Ok(())
    }

    fn bind_step_expressions(
        step: &ForeignApplyStep,
        actions: &mut [&mut ForeignAction],
        row: &mut DestinationRow<'_>,
    ) -> Result<(), AnalysisError> {
        match step {
            ForeignApplyStep::Declare(index) => {
                let ForeignAction::Add(declaration, ..) = &mut *actions[*index] else {
                    unreachable!("declared foreign column action");
                };
                declaration.walk_expressions(row)
            }
            ForeignApplyStep::Apply(index) => Self::bind_action_expressions(actions[*index], row),
        }
    }

    fn bind_action_expressions(
        action: &mut ForeignAction,
        row: &mut DestinationRow<'_>,
    ) -> Result<(), AnalysisError> {
        match action {
            ForeignAction::Check(check) => check.walk(row)?,
            ForeignAction::Default(_, Some(default)) => default.walk_expression(row)?,
            ForeignAction::Generation(_, generation) => generation.walk_expression(row)?,
            ForeignAction::Add(_, column, _, checks) => {
                Self::bind_added_expressions(column, checks, row)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn bind_added_expressions(
        column: &mut ColumnDefinition,
        checks: &mut [CheckConstraint],
        row: &mut DestinationRow<'_>,
    ) -> Result<(), AnalysisError> {
        column.walk_expressions(row)?;
        for check in checks {
            check.walk(row)?;
        }
        Ok(())
    }

    fn rejects_partition_change(
        &self,
        table: &ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let Some(parent) = table.partition_parent() else {
            return Ok(false);
        };
        if self.iter().any(ForeignAction::changes_partition_structure) {
            let problem = ForeignAlterProblem::partition();
            report_foreign_problem(context, &table.source_name, &problem)?;
            return Ok(true);
        }
        if self.iter().any(ForeignAction::changes_inherited_constraint)
            && let Some(reason) =
                InheritanceChange::validate_foreign(&table.table, parent, true, context)?
        {
            let DependencyIdentity::Table(id) = parent else {
                return AnalysisError::raise_unexpected_input("invalid partition parent");
            };
            let Some((key, _)) = context.get_table_by_id(*id) else {
                return AnalysisError::raise_unexpected_none("partition parent");
            };
            let problem = ForeignAlterProblem::parent(key, reason);
            report_foreign_problem(context, &table.source_name, &problem)?;
            return Ok(true);
        }
        Ok(false)
    }
    fn stage(
        ast: &AlterRelation,
        table: &mut ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let mut commands = ast.commands().iter().enumerate().collect::<Vec<_>>();
        commands.sort_by_key(|(_, c)| AlterPass::postgres(c));
        let mut actions = Vec::new();
        let mut pending = Vec::new();
        let mut steps = Vec::new();
        for (index, command) in commands {
            if let AlterCommand::Postgres(c) = command
                && matches!(c.operation(), AlterOperation::AddColumn)
            {
                match table.declare_field(c, context)? {
                    Some(ForeignColumnDeclaration::Skipped(skip)) => {
                        actions.push((index, skip));
                        steps.push(ForeignApplyStep::Apply(index));
                    }
                    Some(ForeignColumnDeclaration::Declared(declaration)) => {
                        pending.push((
                            index,
                            PendingForeignCommand::AddColumn(c, Box::new(declaration)),
                        ));
                        steps.push(ForeignApplyStep::Declare(index));
                    }
                    None => return Ok(None),
                }
            } else if AlterPass::postgres(command) < AlterPass::Declare {
                match command.stage(table, context)? {
                    Some(action) => {
                        actions.push((index, action));
                        steps.push(ForeignApplyStep::Apply(index));
                    }
                    None => return Ok(None),
                }
            } else {
                pending.push((index, PendingForeignCommand::Command(command)));
            }
        }
        for (index, command) in pending {
            let result = match command {
                PendingForeignCommand::Command(command) => command.stage(table, context)?,
                PendingForeignCommand::AddColumn(command, declaration) => {
                    table.finish_column(command, &declaration, context)?
                }
            };
            match result {
                Some(action) => {
                    actions.push((index, action));
                    steps.push(ForeignApplyStep::Apply(index));
                }
                None => return Ok(None),
            }
        }
        actions.sort_by_key(|(index, _)| *index);
        Ok(Some(Self(
            actions.into_iter().map(|(_, action)| action).collect(),
            Vec::new(),
            steps.into(),
        )))
    }
}

#[cfg(test)]
mod test_actions_retain_source_order {
    use crate::{
        sem::{AlterForeignTable, ForeignAction, SemAst},
        test_helpers::{apply_ownership_sql, foreign_schema},
    };
    #[test]
    fn actions_retain_source_order() -> testresult::TestResult {
        let context = foreign_schema("CREATE FOREIGN TABLE f(i integer) SERVER srv;")?;
        let (statement, _context) = apply_ownership_sql(
            context,
            "ALTER FOREIGN TABLE f OPTIONS (ADD x 'one'), ADD COLUMN title text",
        )?
        .into_parts();
        let SemAst::AlterForeignTable(change) = statement else {
            panic!("expected ALTER FOREIGN TABLE")
        };
        let AlterForeignTable::Apply(_, actions) = *change else {
            panic!("expected applicable actions")
        };
        let mut ordered = actions.iter();
        assert!(matches!(ordered.next(), Some(ForeignAction::Options(_))));
        assert!(matches!(ordered.next(), Some(ForeignAction::Add(..))));
        assert!(ordered.next().is_none());

        Ok(())
    }
}

impl ForeignActions {
    pub(crate) fn column_rename(&self) -> Option<&ColumnRename> {
        self.iter().find_map(ForeignAction::column_rename)
    }
}

/// Resolved foreign table targeted by an alteration.
#[derive(Clone, Debug)]
pub struct ForeignTableTarget {
    id: ForeignTableId,
    name: FullName,
}

impl ForeignTableTarget {
    /// Stable identity of the resolved foreign table.
    pub const fn id(&self) -> ForeignTableId {
        self.id
    }
    /// Effective name of the resolved foreign table.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
}

/// Result of resolving a foreign table change.
#[derive(Clone, Debug)]
pub enum AlterForeignTable {
    /// Resolved target and actions ready for catalog application.
    Apply(ForeignTableTarget, ForeignActions),
    /// Missing target with IF EXISTS.
    Skip(FullName),
    /// Failed statement, with any bound target.
    Reject(FullName, Option<ForeignTableId>),
}

impl AlterForeignTable {
    pub(crate) fn apply<T: ParseContext>(&self, mut context: T) -> Result<T, AnalysisError> {
        if let Self::Apply(table, actions) = self {
            context.apply_foreign_table(table.id(), actions)?;
        }
        Ok(context)
    }

    pub(crate) fn analyze(
        ast: &AlterRelation,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        if !matches!(
            ast.kind(),
            AlterRelationKind::Table | AlterRelationKind::ForeignTable
        ) {
            return Ok(None);
        }
        let requested = FullName::from_ast_name(ast.name())?;
        let binding = expand_relation_search_path(context, &requested, |name| {
            context.object_kind(name).map(|kind| (name.clone(), kind))
        });
        if matches!(ast.kind(), AlterRelationKind::Table)
            && !matches!(binding, Some((_, Kind::ForeignTable)))
        {
            return Ok(None);
        }
        context.begin_parameter_type_analysis();
        let result = Self::stage_statement(ast, context, requested, binding).map(Some);
        context.finish_analysis(result)
    }

    fn stage_statement(
        ast: &AlterRelation,
        context: &mut impl ParseContext,
        requested: FullName,
        binding: Option<(FullName, Kind)>,
    ) -> Result<Self, AnalysisError> {
        let Some((name, kind)) = binding else {
            if ast.if_exists() {
                return Ok(Self::Skip(requested));
            }
            return Self::reject(
                context,
                requested,
                None,
                ForeignAlterProblem::missing_relation(),
            );
        };
        if !matches!(kind, Kind::ForeignTable) {
            return Self::reject(context, name, None, ForeignAlterProblem::wrong_kind());
        }
        Self::stage_bound(ast, context, name)
    }

    pub(crate) fn stage_bound(
        ast: &AlterRelation,
        context: &mut impl ParseContext,
        name: FullName,
    ) -> Result<Self, AnalysisError> {
        let Some(installed) = context.foreign_table(&name) else {
            return AnalysisError::raise_unexpected_none("foreign table definition");
        };
        let mut table = ForeignAlterAnalysis {
            table: installed.clone(),
            source_name: name.clone(),
        };
        if table.table.name() != &name {
            table.table.rebind_name(name.clone());
        }
        let Some(mut actions) = ForeignActions::stage(ast, &mut table, context)? else {
            return Ok(Self::Reject(name, Some(table.id())));
        };
        if RelationAlteration::local_not_null(
            ast,
            context,
            &DependencyIdentity::foreign_table(table.id()),
        ) && let Some(previous) = context.foreign_table(&name)
        {
            table.exclude_required_children(previous, &mut actions);
        }
        let mut failed = false;
        table.table.bind_for_alter_analysis(
            context,
            actions.column_rename(),
            &mut |context, problem| {
                if !failed {
                    report_foreign_problem(context, &name, &problem)?;
                    failed = true;
                }
                Ok(())
            },
        )?;
        if failed || actions.rejects_partition_change(&table, context)? {
            return Ok(Self::Reject(name, Some(table.id())));
        }
        if context.analysis_state().has_problems() || context.parameter_inference_needed() {
            return Ok(Self::Reject(name, Some(table.id())));
        }
        actions.bind_new_expressions(&table.table)?;
        Ok(Self::Apply(
            ForeignTableTarget {
                id: table.id(),
                name,
            },
            actions,
        ))
    }
}

#[cfg(test)]
mod test_rejected_statement_preserves_catalog {
    use crate::{
        names::{ColumnName, FullName},
        sem::{AlterForeignTable, AnalysisProblem, SemAst},
        test_helpers::{apply_ownership_sql, foreign_schema},
    };
    #[test]
    fn inherited_column_is_protected_until_detach() -> testresult::TestResult {
        let context = foreign_schema(
            "
            CREATE TABLE p(i integer) PARTITION BY LIST(i);
            CREATE FOREIGN TABLE f(i integer) SERVER srv;
            ALTER TABLE p ATTACH PARTITION f DEFAULT;",
        )?;
        let key = FullName::with_schema("public", "f");
        let original = context.as_catalog().foreign_table(&key).unwrap().clone();
        let (ast, context) = apply_ownership_sql(
            context,
            "ALTER FOREIGN TABLE f DROP COLUMN i, OPTIONS (ADD x 'one')",
        )?
        .into_parts();
        assert!(
            matches!(ast,SemAst::AlterForeignTable(change) if matches!(*change,AlterForeignTable::Reject(_,Some(id)) if id==original.id()))
        );
        assert_eq!(context.problems().len(), 1);
        assert!(
            matches!(&context.problems()[0], AnalysisProblem::QueryAnalysis(problem)
            if problem.message() == format!("cannot alter foreign table {key}: cannot change inherited columns or parents of a foreign partition"))
        );
        let table = context.as_catalog().foreign_table(&key).unwrap();
        assert_eq!(table.partition_parent(), original.partition_parent());
        assert_eq!(table.columns().names(), original.columns().names());
        assert!(table.options().is_empty());
        let context =
            apply_ownership_sql(context, "ALTER TABLE p DETACH PARTITION f")?.into_context();
        let context =
            apply_ownership_sql(context, "ALTER FOREIGN TABLE f DROP COLUMN i")?.into_context();
        let table = context.as_catalog().foreign_table(&key).unwrap();
        assert!(table.partition_parent().is_none());
        assert!(table.columns().names().is_empty());
        Ok(())
    }

    #[test]
    fn rejected_statement_preserves_catalog() -> testresult::TestResult {
        let context = foreign_schema("CREATE FOREIGN TABLE f(i integer) SERVER srv;")?;
        let key = FullName::with_schema("public", "f");
        let id = context.as_catalog().foreign_table(&key).unwrap().id();
        let context = apply_ownership_sql(
            context,
            "ALTER FOREIGN TABLE f ADD COLUMN j text, OPTIONS (ADD x 'one')",
        )?
        .into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let (statement, context) = apply_ownership_sql(
            context,
            "ALTER FOREIGN TABLE f DROP COLUMN i, OPTIONS (ADD x 'two')",
        )?
        .into_parts();
        let SemAst::AlterForeignTable(change) = statement else {
            panic!("expected foreign alteration")
        };
        assert!(matches!(*change, AlterForeignTable::Reject(_,Some(target)) if target == id));
        assert_eq!(context.problems().len(), 1);
        assert!(
            matches!(&context.problems()[0], AnalysisProblem::QueryAnalysis(problem)
            if problem.message() == format!("cannot alter foreign table {key}: option x already exists"))
        );
        let table = context.as_catalog().foreign_table(&key).unwrap();
        assert_eq!(table.id(), id);
        assert_eq!(table.options()[0].value(), "one");
        assert_eq!(
            table.columns().names(),
            [ColumnName::from("i"), ColumnName::from("j")]
        );

        Ok(())
    }
}

pub(in crate::sem) fn report_and_reject<T>(
    context: &mut impl ParseContext,
    name: &FullName,
    reason: ForeignAlterProblem,
) -> Result<Option<T>, AnalysisError> {
    report_foreign_problem(context, name, &reason)?;
    Ok(None)
}

fn report_foreign_problem(
    context: &mut impl ParseContext,
    name: &FullName,
    reason: &ForeignAlterProblem,
) -> Result<(), AnalysisError> {
    context.report_analysis_problem(AnalysisProblem::query_analysis(
        sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
        &format!("cannot alter foreign table {name}: {reason}"),
    ))
}

impl AlterForeignTable {
    fn reject(
        context: &mut impl ParseContext,
        name: FullName,
        id: Option<ForeignTableId>,
        reason: ForeignAlterProblem,
    ) -> Result<Self, AnalysisError> {
        report_foreign_problem(context, &name, &reason)?;
        Ok(Self::Reject(name, id))
    }
}

trait StageForeignCommand {
    fn stage(
        &self,
        table: &mut ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> ActionResult;
}
impl StageForeignCommand for AlterCommand {
    fn stage(
        &self,
        table: &mut ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        if self.changes_owner() {
            return table.change_owner(self, context);
        }
        if let Some(change) = ActivationChange::from_ast(self) {
            return ForeignAction::activate(
                change,
                context,
                table.table.name(),
                &table.source_name,
            );
        }
        match self {
            Self::Rename(to) => table.move_to(FullName::from_ast_name(to)?, false, context),
            Self::SetSchema(to) => table.move_to(FullName::from_ast_name(to)?, true, context),
            Self::RenameColumn(old, new) => table.rename_field(old, new, context),
            Self::Postgres(c) => c.operation().stage_foreign(c, table, context),
            _ => table.reject(context, ForeignAlterProblem::invalid_action()),
        }
    }
}

impl ForeignAlterAnalysis {
    fn change_owner(
        &mut self,
        command: &AlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterObjSubCommand::ChangeOwner(owner) =
            AlterObjSubCommand::from_ast_owner(command, context)?
        else {
            return AnalysisError::raise_unexpected_none("owner change");
        };
        if !owner.can_apply() {
            return self.reject(context, ForeignAlterProblem::invalid_owner());
        }
        self.table.set_owner(&owner);
        Ok(Some(ForeignAction::owner(owner)))
    }

    fn move_to(
        &mut self,
        to: FullName,
        moving: bool,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let destination = if moving {
            self.table
                .name()
                .replace_schema(&SchemaName::from(to.name().as_str()))
        } else {
            FullName::new(&None, &self.table.name().schema().cloned(), to.name())
        };
        if moving && postgres_creation_schema(context, destination.schema()).is_none() {
            return self.reject(context, ForeignAlterProblem::missing_schema(&destination));
        }
        if !(moving && self.table.name() == &destination)
            && (context.object_kind(&destination).is_some()
                || context.get_type_impl(&destination).is_some())
        {
            return self.reject(
                context,
                ForeignAlterProblem::duplicate_relation(&destination),
            );
        }
        let old = self.table.rebind_name(destination.clone());
        Ok(Some(ForeignAction::relocate(old, destination)))
    }
}

#[cfg(test)]
mod test_relation_rename_preserves_identity {
    use crate::{
        names::FullName,
        test_helpers::{foreign_schema, schema_postgres},
    };
    #[test]
    fn relation_rename_preserves_identity() -> testresult::TestResult {
        let context = foreign_schema("CREATE FOREIGN TABLE f(i integer) SERVER srv;")?;
        let key = FullName::with_schema("public", "f");
        let id = context.as_catalog().foreign_table(&key).unwrap().id();
        let row = context.as_catalog().catalog_type_id(&key).unwrap();
        let context = schema_postgres("ALTER FOREIGN TABLE f RENAME TO moved", context)?;
        let moved = FullName::with_schema("public", "moved");
        assert!(context.as_catalog().foreign_table(&key).is_none());
        assert_eq!(context.as_catalog().catalog_type_id(&moved), Some(row));
        assert_eq!(
            context.as_catalog().foreign_table_by_id(id).unwrap().name(),
            &moved
        );
        Ok(())
    }
}

impl ForeignAlterAnalysis {
    fn rename_field(
        &mut self,
        old: &str,
        new: &str,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let target = TableName::from(self.table.name().clone());
        let old = ColumnName::from(old);
        let new = ColumnName::from(new);
        let rename =
            ColumnRename::bind_columns(&target, Some(self.table.columns()), &old, &new, false)
                .for_foreign(self.table.id());
        if rename.source().is_none() {
            return self.reject(context, ForeignAlterProblem::missing_column(&old));
        }
        if !rename.can_apply() {
            return self.reject(context, ForeignAlterProblem::duplicate_column(&new));
        }
        self.table.rename_column(&rename);
        Ok(Some(ForeignAction::rename(rename)))
    }
}

pub(in crate::sem) type ActionResult = Result<Option<ForeignAction>, AnalysisError>;

impl ForeignAction {
    const fn changes_partition_structure(&self) -> bool {
        matches!(
            self,
            Self::Add(..)
                | Self::Drop(..)
                | Self::Type(_)
                | Self::Rename(_)
                | Self::Attach(_)
                | Self::Detach(_)
        )
    }
    const fn changes_inherited_constraint(&self) -> bool {
        matches!(
            self,
            Self::DropCheck(_) | Self::Enforcement(..) | Self::Nullability(_, false, _)
        )
    }

    fn rename(rename: ColumnRename) -> Self {
        Self::Rename(Box::new(rename))
    }
    fn add(
        declaration: &ColumnDefinition,
        column: &ColumnDefinition,
        options: &[FdwOption],
        checks: Vec<CheckConstraint>,
    ) -> Self {
        Self::Add(
            Box::new(declaration.clone()),
            Box::new(column.clone()),
            options.to_vec(),
            checks,
        )
    }
    fn check(check: CheckConstraint) -> Self {
        Self::Check(Box::new(check))
    }
    pub(crate) fn setting(setting: AlterObjSubCommand) -> Self {
        Self::Setting(Box::new(setting))
    }
    const fn storage(name: ColumnName, storage: Option<TypeStorage>) -> Self {
        Self::Storage(name, storage)
    }
    pub(crate) fn column_type(change: AlterColumnType) -> Self {
        Self::Type(Box::new(change))
    }
    pub(crate) fn generation(name: ColumnName, generation: GeneratedColumnConstraint) -> Self {
        Self::Generation(name, Box::new(generation))
    }
    pub(crate) const fn column_default(
        name: ColumnName,
        default: Option<Box<DefaultColumnConstraint>>,
    ) -> Self {
        Self::Default(name, default)
    }
    pub(crate) const fn nullability(name: ColumnName, value: bool) -> Self {
        Self::Nullability(name, value, false)
    }
    pub(crate) const fn skip(name: ColumnName) -> Self {
        Self::Skip(name)
    }
    const fn skip_constraint(name: String) -> Self {
        Self::SkipConstraint(name)
    }
    const fn validate(name: String) -> Self {
        Self::Validate(name)
    }
    const fn drop_check(name: String) -> Self {
        Self::DropCheck(name)
    }
    const fn owner(owner: OwnerSpecification) -> Self {
        Self::Owner(owner)
    }
    const fn options(changes: Vec<ForeignOptionChange>) -> Self {
        Self::Options(changes)
    }
    const fn relocate(old: FullName, new: FullName) -> Self {
        Self::Move(old, new)
    }
    const fn enforcement(name: String, enforced: bool) -> Self {
        Self::Enforcement(name, enforced)
    }
    const fn attach(id: DependencyIdentity) -> Self {
        Self::Attach(id)
    }
    const fn detach(id: DependencyIdentity) -> Self {
        Self::Detach(id)
    }
    const fn drop_columns(names: Vec<ColumnName>, removals: Vec<DependencyRegistration>) -> Self {
        Self::Drop(names, removals)
    }
    pub(crate) fn relocation(&self) -> Option<(&FullName, &FullName)> {
        if let Self::Move(old, new) = self
            && old != new
        {
            Some((old, new))
        } else {
            None
        }
    }
    pub(crate) fn dropped_columns(&self) -> Option<(&[ColumnName], &[DependencyRegistration])> {
        if let Self::Drop(names, removals) = self {
            Some((names, removals))
        } else {
            None
        }
    }
    pub(crate) const fn activation(&self) -> Option<&ActivationChange> {
        if let Self::Activation(change) = self {
            Some(change)
        } else {
            None
        }
    }
    fn activate(
        mut change: ActivationChange,
        context: &mut impl ParseContext,
        name: &FullName,
        target: &FullName,
    ) -> ActionResult {
        if matches!(change.selector(), ActivationSelector::Rule(_)) {
            return report_and_reject(context, target, ForeignAlterProblem::rule_activation());
        }
        change.resolve_foreign(context, name)?;
        if !change.can_apply() {
            return report_and_reject(context, target, ForeignAlterProblem::trigger_activation());
        }
        Ok(Some(Self::Activation(change)))
    }
}

impl ForeignAction {
    pub(crate) fn column_rename(&self) -> Option<&ColumnRename> {
        if let Self::Rename(change) = self {
            Some(change)
        } else {
            None
        }
    }
}
trait ForeignTableOperation {
    fn stage_foreign(
        self,
        c: &PostgresAlterCommand,
        table: &mut ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> ActionResult;
}
impl ForeignTableOperation for AlterOperation {
    fn stage_foreign(
        self,
        c: &PostgresAlterCommand,
        table: &mut ForeignAlterAnalysis,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let name = ColumnName::from(c.name().as_str());
        let relation = table.table.name().clone();
        let action = match self {
            Self::AddInherit => table.attach_parent(c, context),
            Self::DropInherit => table.detach_parent(c, context),
            Self::AddConstraint => table.add_check(c.definition(), context),
            Self::AlterConstraint => table.change_enforcement(c.definition(), context),
            Self::DropConstraint | Self::ValidateConstraint => table.change_named(c, context),
            Self::GenericOptions => table.analyze_options(c, None, context),
            Self::AlterColumnGenericOptions => table.analyze_options(c, Some(name), context),
            Self::AlterColumnType => AlterColumnType::stage_foreign(
                table.table.columns(),
                &relation,
                &table.source_name,
                name,
                c.definition(),
                context,
            ),
            Self::ColumnDefault => AlterObjSubCommand::stage_foreign(
                table.table.columns(),
                &relation,
                &table.source_name,
                name,
                c.definition(),
                context,
            ),
            Self::SetExpression => GeneratedColumnConstraint::stage_foreign(
                table.table.columns(),
                &relation,
                &table.source_name,
                name,
                c.definition(),
                context,
            ),
            Self::DropColumn => table.drop_field(name, c, context),
            Self::SetStorage => table.set_storage(name, c, context),
            Self::SetCompression => table.reject(context, ForeignAlterProblem::compression()),
            _ if ColumnAttributeAction::is_ast_operation(&c.operation()) => {
                AlterColumnAttributes::stage_foreign(
                    table.table.columns(),
                    &table.source_name,
                    name,
                    c,
                    context,
                )
            }
            _ => table.reject(context, ForeignAlterProblem::unsupported(c)),
        }?;
        if let Some(action) = &action
            && (matches!(
                self,
                Self::AlterColumnType | Self::ColumnDefault | Self::SetExpression
            ) || ColumnAttributeAction::is_ast_operation(&c.operation()))
        {
            table.table.apply_action(action, context)?;
        }
        Ok(action)
    }
}

impl ForeignAlterAnalysis {
    fn analyze_options(
        &mut self,
        c: &PostgresAlterCommand,
        column: Option<ColumnName>,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::GenericOptions(options) = c.definition() else {
            return AnalysisError::raise_unexpected_none("foreign options");
        };
        let mut changes = Vec::new();
        for option in options {
            let request =
                match ForeignOptionRequest::from_option(column.clone(), option, self, context)? {
                    Some(value) => value,
                    None => return Ok(None),
                };
            match self.stage_option(request, context)? {
                Some(change) => changes.push(change),
                None => return Ok(None),
            }
        }

        Ok(Some(ForeignAction::options(changes)))
    }
}

impl ForeignAlterAnalysis {
    fn change_enforcement(
        &mut self,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::ConstraintFlags(flags) = definition else {
            return AnalysisError::raise_unexpected_none("constraint flags");
        };
        if !self.table.has_named_check(flags.name()) {
            return self.reject(
                context,
                ForeignAlterProblem::missing_constraint(flags.name()),
            );
        };
        let Some(enforced) = flags.enforced() else {
            return self.reject(context, ForeignAlterProblem::check_attribute());
        };
        if flags.deferrability().is_some() || flags.no_inherit().is_some() {
            return self.reject(context, ForeignAlterProblem::check_attribute());
        }
        let action = ForeignAction::enforcement(flags.name().clone(), enforced);
        self.table.apply_action(&action, context)?;
        Ok(Some(action))
    }
    fn change_named(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        if self.table.has_named_check(c.name()) {
            let action = if matches!(c.operation(), AlterOperation::DropConstraint) {
                ForeignAction::drop_check(c.name().clone())
            } else {
                ForeignAction::validate(c.name().clone())
            };
            self.table.apply_action(&action, context)?;
            return Ok(Some(action));
        }
        if c.missing_ok() {
            return Ok(Some(ForeignAction::skip_constraint(c.name().clone())));
        }
        self.reject(context, ForeignAlterProblem::missing_constraint(c.name()))
    }
}

fn analyze_foreign_check(
    syntax: &AstConstraint,
    context: &mut impl ParseContext,
    scope: &ScalarAnalysisContext<'_>,
    table: &mut ForeignTable,
) -> Result<CheckConstraint, AnalysisError> {
    let mut check = CheckConstraint::from_ast_expression(syntax, context, scope, true)?;
    check.bind_foreign_row();
    table.add_analyzed_check(check, context)
}

impl ForeignChecks {
    pub(crate) fn add_analyzed(
        &mut self,
        mut check: CheckConstraint,
        context: &mut impl ParseContext,
    ) -> Result<CheckConstraint, AnalysisError> {
        if !check.name().is_empty()
            && self
                .items
                .iter()
                .any(|previous| previous.name() == check.name())
        {
            check.reject_duplicate_name(context)?;
            return Ok(check);
        }
        self.push_resolved(check.clone());
        Ok(check)
    }
}

struct ForeignParent {
    name: FullName,
    id: DependencyIdentity,
}
impl ForeignParent {
    fn resolve(
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
        target: &FullName,
    ) -> Result<Option<Self>, AnalysisError> {
        let AlterDefinition::Relation(parent) = command.definition() else {
            return AnalysisError::raise_unexpected_none("parent relation");
        };
        let name = FullName::from_ast_name(parent)?;
        let Some(id) = InheritanceChange::resolve(&name, context) else {
            return report_and_reject(context, target, ForeignAlterProblem::missing_parent(&name));
        };
        Ok(Some(Self { name, id }))
    }
}
impl ForeignAlterAnalysis {
    fn attach_parent(
        &mut self,
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let parent = match ForeignParent::resolve(command, context, &self.source_name)? {
            Some(parent) => parent,
            None => return Ok(None),
        };
        if self.table.parents().contains(&parent.id) {
            return self.reject(context, ForeignAlterProblem::inheritance(&parent.name));
        }
        if let Some(reason) =
            InheritanceChange::validate_foreign(&self.table, &parent.id, false, context)?
        {
            return self.reject(context, ForeignAlterProblem::parent(&parent.name, reason));
        }
        self.table.attach_parent(&parent.id);
        Ok(Some(ForeignAction::attach(parent.id)))
    }
}
#[cfg(test)]
mod test_inherit_rejects_duplicate_parent {
    use crate::{
        names::FullName,
        test_helpers::{apply_ownership_sql, foreign_schema},
    };
    #[test]
    fn inherit_rejects_duplicate_parent() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE FOREIGN TABLE f(i integer) SERVER srv;
             CREATE TABLE p(i integer); ALTER FOREIGN TABLE f INHERIT p;",
        )?;
        let key = FullName::with_schema("public", "f");
        let context =
            apply_ownership_sql(context, "ALTER FOREIGN TABLE f INHERIT p")?.into_context();
        assert!(!context.problems().is_empty());
        assert_eq!(
            context
                .as_catalog()
                .foreign_table(&key)
                .unwrap()
                .parents()
                .len(),
            1
        );
        Ok(())
    }
}
impl ForeignAlterAnalysis {
    fn detach_parent(
        &mut self,
        command: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let parent = match ForeignParent::resolve(command, context, &self.source_name)? {
            Some(parent) => parent,
            None => return Ok(None),
        };
        let Some(removed) = self.table.detach_parent(&parent.id, context) else {
            return self.reject(context, ForeignAlterProblem::inheritance(&parent.name));
        };
        Ok(Some(ForeignAction::detach(removed)))
    }
}

#[cfg(test)]
mod test_no_inherit_requires_existing_parent {
    use crate::{
        names::FullName,
        test_helpers::{apply_ownership_sql, foreign_schema},
    };
    #[test]
    fn no_inherit_requires_existing_parent() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE TABLE p(i integer);
             CREATE FOREIGN TABLE f() INHERITS (p) SERVER srv;
             ALTER FOREIGN TABLE f NO INHERIT p;",
        )?;
        let key = FullName::with_schema("public", "f");
        assert!(
            context
                .as_catalog()
                .foreign_table(&key)
                .unwrap()
                .parents()
                .is_empty()
        );
        let context =
            apply_ownership_sql(context, "ALTER FOREIGN TABLE f NO INHERIT p")?.into_context();
        assert!(!context.problems().is_empty());
        Ok(())
    }
}

impl ForeignAlterAnalysis {
    fn add_check(
        &mut self,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::Constraint(syntax) = definition else {
            return AnalysisError::raise_unexpected_none("table constraint");
        };
        if !syntax.is_check() {
            return self.reject(context, ForeignAlterProblem::constraint());
        }
        let target = TableName::from(self.table.name().clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.table.columns().check_scope_columns()),
            &target,
            None,
        );
        let check = analyze_foreign_check(syntax, context, &scope, &mut self.table)?;
        Ok(Some(ForeignAction::check(check)))
    }
    fn set_storage(
        &mut self,
        name: ColumnName,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = self.table.columns().get_column_def(&name) else {
            return self.reject(context, ForeignAlterProblem::missing_column(&name));
        };
        let Some(change) =
            AlterObjSubCommand::column_setting(c, context, self.table.name(), column)?
        else {
            return self.reject(context, ForeignAlterProblem::storage(&name));
        };
        let AlterObjSubCommand::ColumnStorage(_, strategy) = &change else {
            return AnalysisError::raise_unexpected_none("storage strategy");
        };
        let storage = if strategy.eq_ignore_ascii_case("default") {
            None
        } else {
            let Some(storage) = TypeStorage::parse(strategy) else {
                return self.reject(context, ForeignAlterProblem::storage_type(strategy));
            };
            if storage != TypeStorage::Plain
                && let Some(ty) = column.get_type()
                && ty.is_array() == Some(false)
                && let Some(key) = ty.effective_name(context)
                && let Some(definition) = context.get_type_impl(key)
                && let Some(layout) = definition.physical_layout()
                && layout.is_varlena() == Some(false)
            {
                return self.reject(context, ForeignAlterProblem::plain_storage(&name));
            }
            Some(storage)
        };
        self.table.set_column_storage(&name, storage);
        Ok(Some(ForeignAction::storage(name, storage)))
    }
}

#[cfg(test)]
mod test_storage_applies_to_the_bound_column {
    use crate::{
        names::{ColumnName, FullName},
        sem::TypeStorage,
        test_helpers::foreign_schema,
    };
    #[test]
    fn storage_applies_to_the_bound_column() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE FOREIGN TABLE f(j text) SERVER srv;
             ALTER FOREIGN TABLE f ALTER COLUMN j SET STORAGE EXTERNAL;",
        )?;
        let key = FullName::with_schema("public", "f");
        let table = context.as_catalog().foreign_table(&key).unwrap();
        assert_eq!(
            table.column_storage(&ColumnName::from("j")),
            Some(TypeStorage::External)
        );
        Ok(())
    }
}

impl ForeignAlterAnalysis {
    fn declare_field(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Option<ForeignColumnDeclaration>, AnalysisError> {
        let AlterDefinition::Column(column, options) = c.definition() else {
            return AnalysisError::raise_unexpected_none("added column");
        };
        let name = ColumnName::from(column.name().as_str());
        if self.table.columns().get_column_def(&name).is_some() {
            if c.missing_ok() {
                return Ok(Some(ForeignColumnDeclaration::Skipped(
                    ForeignAction::skip(name),
                )));
            }
            return self.reject(context, ForeignAlterProblem::duplicate_column(&name));
        }
        if let Some(key) = FdwOption::duplicate_names(options).next() {
            return self.reject(context, ForeignAlterProblem::duplicate_option(key));
        }
        let declaration = ColumnDefinition::declare(
            column,
            context,
            &TableName::from(self.table.name().clone()),
        )?;
        if declaration.get_type().is_none() {
            return self.reject(context, ForeignAlterProblem::column_type(&name));
        }
        self.table.declare_column(&name, &declaration, options);
        Ok(Some(ForeignColumnDeclaration::Declared(declaration)))
    }
}

#[cfg(test)]
mod test_added_column_options_allow_set {
    use crate::{
        names::{ColumnName, FullName},
        test_helpers::foreign_schema,
    };
    #[test]
    fn added_column_options_allow_set() -> testresult::TestResult {
        let context = foreign_schema("CREATE FOREIGN TABLE f(i integer) SERVER srv;
             ALTER FOREIGN TABLE f ADD COLUMN j text OPTIONS (field 'remote_j'); ALTER FOREIGN TABLE f ALTER COLUMN j OPTIONS (SET field 'new_j');")?;
        let key = FullName::with_schema("public", "f");
        let table = context.as_catalog().foreign_table(&key).unwrap();
        assert_eq!(
            table.column_options(&ColumnName::from("j"))[0].value(),
            "new_j"
        );
        Ok(())
    }
}

impl ForeignAlterAnalysis {
    fn finish_column(
        &mut self,
        c: &PostgresAlterCommand,
        declaration: &ColumnDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::Column(column, options) = c.definition() else {
            return AnalysisError::raise_unexpected_none("added column");
        };
        let name = ColumnName::from(column.name().as_str());
        let target = TableName::from(self.table.name().clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.table.columns().check_scope_columns()),
            &target,
            None,
        );
        let Some(mut def) = self.table.columns().get_column_def(&name).cloned() else {
            return AnalysisError::raise_unexpected_none("staged column");
        };
        let permitted = def.resolve_foreign_constraints(column, context, &target, &name, &scope)?;
        if !permitted || !def.declaration_can_apply() {
            return self.reject(context, ForeignAlterProblem::declaration(&name));
        }
        let mut checks = Vec::new();
        for check in column.constraints().iter().filter(|check| check.is_check()) {
            checks.push(analyze_foreign_check(
                check,
                context,
                &scope,
                &mut self.table,
            )?);
        }
        self.table.finish_column(&def, &[])?;
        Ok(Some(ForeignAction::add(declaration, &def, options, checks)))
    }
}

struct ForeignColumnUses<'a> {
    table: ForeignTableId,
    names: &'a [ColumnName],
    found: bool,
}

impl SemanticVisitor for ForeignColumnUses<'_> {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn schema_foreign_column(
        &mut self,
        id: ForeignTableId,
        name: &ColumnName,
    ) -> Result<(), AnalysisError> {
        self.found |= self.table == id && self.names.contains(name);
        Ok(())
    }
}
impl ForeignColumnUses<'_> {
    fn in_expression(
        expression: &SemScalarExpr,
        table: ForeignTableId,
        names: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        let mut uses = ForeignColumnUses {
            table,
            names,
            found: false,
        };
        expression.visit(&mut uses)?;
        Ok(uses.found)
    }
}
impl ForeignChecks {
    pub(crate) fn remove_referencing(
        &mut self,
        id: ForeignTableId,
        names: &[ColumnName],
    ) -> Result<(), AnalysisError> {
        for index in (0..self.items.len()).rev() {
            if ForeignColumnUses::in_expression(self.items[index].expression(), id, names)? {
                self.items.remove(index);
            }
        }
        Ok(())
    }
}
impl ForeignAlterAnalysis {
    fn drop_field(
        &mut self,
        name: ColumnName,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let binding = self.table.columns().get_column_def(&name);
        if ColumnDrop::skips_missing(binding, c.missing_ok()) {
            return Ok(Some(ForeignAction::skip(name)));
        }
        if binding.is_none() {
            return self.reject(context, ForeignAlterProblem::missing_column(&name));
        }
        let mut names = vec![name.clone()];
        for (key, column) in self.table.columns().named_columns() {
            if let Some(generation) = column.generated_constraint()
                && ForeignColumnUses::in_expression(
                    generation.expression(),
                    self.table.id(),
                    &names,
                )?
            {
                if !c.cascade() {
                    return self.reject(
                        context,
                        ForeignAlterProblem::dependent_generation(key, &name),
                    );
                }
                names.push(key.clone());
            }
        }
        let targets = names
            .iter()
            .map(|key| DependencyIdentity::foreign_column(self.table.id(), key))
            .collect::<Vec<_>>();
        let Some(removals) = ColumnDrop::plan_columns(
            context,
            &mut DependencyDropAnalysis::default(),
            &targets,
            c.cascade(),
        )?
        else {
            return self.reject(context, ForeignAlterProblem::dependents(&name));
        };
        self.table.remove_columns(&names)?;
        Ok(Some(ForeignAction::drop_columns(names, removals)))
    }
}

#[cfg(test)]
mod test_drop_checks_view_and_generation_dependencies {
    use crate::{
        names::{ColumnName, FullName},
        test_helpers::{apply_ownership_sql, foreign_schema},
    };
    #[test]
    fn drop_checks_view_and_generation_dependencies() -> testresult::TestResult {
        let context = foreign_schema("CREATE FOREIGN TABLE f(i integer, t text, j integer GENERATED ALWAYS AS (i) STORED) SERVER srv;
             CREATE VIEW v AS SELECT i FROM f; ALTER FOREIGN TABLE f RENAME COLUMN i TO n;")?;
        let key = FullName::with_schema("public", "f");
        let view = FullName::with_schema("public", "v");
        let context = apply_ownership_sql(context, "ALTER FOREIGN TABLE f DROP COLUMN n RESTRICT")?
            .into_context();
        assert!(!context.problems().is_empty());
        assert!(context.as_catalog().get_view_impl(&view).is_some());
        assert_eq!(
            context
                .as_catalog()
                .foreign_table(&key)
                .unwrap()
                .columns()
                .names()
                .len(),
            3
        );
        let context = apply_ownership_sql(context, "ALTER FOREIGN TABLE f DROP COLUMN n CASCADE")?
            .into_context();
        assert!(context.as_catalog().get_view_impl(&view).is_none());
        assert_eq!(
            context
                .as_catalog()
                .foreign_table(&key)
                .unwrap()
                .columns()
                .names(),
            [ColumnName::from("t")]
        );

        Ok(())
    }
}
