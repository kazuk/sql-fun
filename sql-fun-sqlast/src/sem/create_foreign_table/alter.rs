//! PostgreSQL foreign table actions and staged catalog changes.
mod problem;
use crate::context::{ForeignTableInfoWrite, SchemaFileContext};
use crate::sem::create_foreign_table::ForeignChecks;
use crate::sem::{ForeignTableDefinition, ForeignTableId};
use crate::{
    ast::{
        AlterCommand, AlterRelation, AlterRelationKind, FdwOption,
        TableConstraint as AstConstraint,
        ddl::{
            AlterDefinition, AlterOperation, GenericAction, GenericOption, PostgresAlterCommand,
        },
    },
    context::{
        ParseContext,
        dependency::{DependencyDropAnalysis, DependencyIdentity, DependencyRegistration},
    },
    names::{ColumnName, FullName, SchemaName, TableName},
    sem::{
        ActivationChange, ActivationSelector, AlterColumnAttributes, AlterColumnType,
        AlterObjSubCommand, AnalysisError, AnalysisProblem, CheckConstraint, ColumnAttributeAction,
        ColumnDefinition, ColumnDrop, ColumnRename, DefaultColumnConstraint,
        GeneratedColumnConstraint, InheritanceChange, Kind, OwnerSpecification,
        ScalarAnalysisContext, SemScalarExpr, TypeStorage,
        relation_alteration::AlterPass,
        search_path::{expand_relation_search_path, postgres_creation_schema},
        traversal::SemanticVisitor,
    },
};
pub use problem::{ForeignAlterProblem, ForeignOperation};
use sql_fun_core::IVec;
use std::borrow::Cow;

/// One bound foreign-table option operation, scoped to the table or a column.
#[derive(Clone, Debug)]
pub enum ForeignOptionChange {
    /// Introduce an option.
    Add(Option<ColumnName>, FdwOption),
    /// Replace an existing option.
    Set(Option<ColumnName>, FdwOption),
    /// Remove an existing option.
    Drop(Option<ColumnName>, String),
}

trait ForeignOptionOperation {
    fn foreign_option(
        self,
        column: Option<ColumnName>,
        option: &GenericOption,
    ) -> Result<ForeignOptionChange, ForeignAlterProblem>;
}
impl ForeignOptionOperation for GenericAction {
    fn foreign_option(
        self,
        column: Option<ColumnName>,
        option: &GenericOption,
    ) -> Result<ForeignOptionChange, ForeignAlterProblem> {
        Ok(match self {
            Self::Add | Self::Unspecified => {
                ForeignOptionChange::add(column, ForeignOptionChange::required_value(option)?)
            }
            Self::Set => {
                ForeignOptionChange::set(column, ForeignOptionChange::required_value(option)?)
            }
            Self::Drop => ForeignOptionChange::drop_option(column, option.name()),
        })
    }
}
impl ForeignTableDefinition {
    fn options_for(
        &mut self,
        column: &Option<ColumnName>,
    ) -> Result<&mut Vec<FdwOption>, ForeignAlterProblem> {
        let options = if let Some(column) = column {
            if self.columns.get_column_def(column).is_none() {
                return Err(ForeignAlterProblem::missing_column(column));
            }
            self.column_options.get_or_insert(column)
        } else {
            &mut self.options
        };
        Ok(options)
    }
}
impl ForeignOptionChange {
    fn required_value(option: &GenericOption) -> Result<FdwOption, ForeignAlterProblem> {
        option
            .fdw_option()
            .ok_or_else(|| ForeignAlterProblem::option_value(option.name()))
    }
    const fn add(column: Option<ColumnName>, value: FdwOption) -> Self {
        Self::Add(column, value)
    }
    const fn set(column: Option<ColumnName>, value: FdwOption) -> Self {
        Self::Set(column, value)
    }
    fn drop_option(column: Option<ColumnName>, name: &str) -> Self {
        Self::Drop(column, name.to_owned())
    }
    fn mutate(&self, options: &mut Vec<FdwOption>, name: &str) -> Result<(), ForeignAlterProblem> {
        match (self, options.iter().position(|v| v.name() == name)) {
            (Self::Add(_, value), None) => options.push(value.clone()),
            (Self::Add(..), Some(_)) => return Err(ForeignAlterProblem::duplicate_option(name)),
            (Self::Set(_, value), Some(i)) => options[i] = value.clone(),
            (Self::Drop(..), Some(i)) => {
                options.remove(i);
            }
            (_, None) => return Err(ForeignAlterProblem::missing_option(name)),
        }
        Ok(())
    }
    pub(super) fn apply(
        &self,
        table: &mut ForeignTableDefinition,
    ) -> Result<(), ForeignAlterProblem> {
        let (column, name) = match self {
            Self::Add(c, v) | Self::Set(c, v) => (c, v.name()),
            Self::Drop(c, n) => (c, n.as_str()),
        };
        self.mutate(table.options_for(column)?, name)?;
        if let Some(column) = column {
            table.column_options.remove_empty(column);
        }
        Ok(())
    }
}

/// An analyzed operation in source order.
#[derive(Clone, Debug)]
pub enum ForeignAction {
    /// Parent identity and attachment direction.
    Inheritance(DependencyIdentity, bool),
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
    /// Added column and its resolved declaration.
    Add(Box<ColumnDefinition>),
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
    /// Applied storage, statistics or column options.
    Setting(Box<AlterObjSubCommand>),
    /// Replacement generation expression.
    Generation(ColumnName, Box<GeneratedColumnConstraint>),
    /// Conditional constraint drop that found no matching constraint.
    SkipConstraint(String),
    /// Changed enforcement state.
    Enforcement(String, bool),
    /// Required or optional column.
    Nullability(ColumnName, bool),
    /// Wrapper options in declaration order.
    Options(Vec<ForeignOptionChange>),
    /// Conditional column action that did not apply.
    Skip(ColumnName),
}

/// Bound actions in SQL source order, after PostgreSQL pass ordering.
#[derive(Clone, Debug)]
pub struct ForeignActions(IVec<ForeignAction>);

impl<'a> IntoIterator for &'a ForeignActions {
    type Item = &'a ForeignAction;
    type IntoIter = std::slice::Iter<'a, ForeignAction>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl ForeignActions {
    /// Inspect the actions in the order written.
    pub fn iter(&self) -> std::slice::Iter<'_, ForeignAction> {
        self.0.iter()
    }

    fn stage(
        ast: &AlterRelation,
        table: &mut ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> Result<Result<Self, ForeignAlterProblem>, AnalysisError> {
        let mut commands = ast.commands().iter().enumerate().collect::<Vec<_>>();
        commands.sort_by_key(|(_, c)| AlterPass::postgres(c));
        let mut actions = Vec::new();
        let mut pending = Vec::new();
        for (index, command) in commands {
            if let AlterCommand::Postgres(c) = command
                && matches!(c.operation(), AlterOperation::AddColumn)
            {
                match table.declare_field(c, context)? {
                    Ok(Some(skip)) => actions.push((index, skip)),
                    Ok(None) => pending.push((index, command)),
                    Err(reason) => return Ok(Err(reason)),
                }
            } else if AlterPass::postgres(command) < AlterPass::Declare {
                match command.stage(table, context)? {
                    Ok(action) => actions.push((index, action)),
                    Err(reason) => return Ok(Err(reason)),
                }
            } else {
                pending.push((index, command));
            }
        }
        for (index, command) in pending {
            match command.stage(table, context)? {
                Ok(action) => actions.push((index, action)),
                Err(reason) => return Ok(Err(reason)),
            }
        }
        actions.sort_by_key(|(index, _)| *index);
        Ok(Ok(Self(
            actions.into_iter().map(|(_, action)| action).collect(),
        )))
    }

    fn column_rename(&self) -> Option<&ColumnRename> {
        self.iter().find_map(ForeignAction::column_rename)
    }

    pub(crate) fn publish(
        &self,
        table: &ForeignTableDefinition,
        catalog: &mut SchemaFileContext,
    ) -> Result<(), AnalysisError> {
        for action in self {
            if let Some(rename) = action.column_rename() {
                catalog.rename_foreign_column(table.id(), rename)?;
            }
            if let Some((old, new)) = action.relocation() {
                catalog.move_foreign_type(old, new)?;
            }
        }
        catalog.register_foreign_table(table)?;
        for action in self {
            if let Some((names, removals)) = action.dropped_columns() {
                catalog.remove_foreign_dependencies(table.id(), names, removals)?;
            }
            if let Some((old, _)) = action.relocation() {
                catalog.hide_foreign_table(old);
            }
            if let Some(change) = action.activation() {
                catalog.activate_foreign_triggers(change)?;
            }
        }
        Ok(())
    }
}

/// Result of resolving and staging a foreign table change.
#[derive(Clone, Debug)]
pub enum AlterForeignTable {
    /// Complete replacement definition with its original identity.
    Apply(Box<ForeignTableDefinition>, ForeignActions),
    /// Missing target with IF EXISTS.
    Skip(FullName),
    /// Failed statement, with any bound target and the failure reason.
    Reject(FullName, Option<ForeignTableId>, ForeignAlterProblem),
}

impl AlterForeignTable {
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
        let result = Self::stage_statement(ast, context, requested, binding);
        context.finish_analysis(result)
    }

    fn stage_statement(
        ast: &AlterRelation,
        context: &mut impl ParseContext,
        requested: FullName,
        binding: Option<(FullName, Kind)>,
    ) -> Result<Option<Self>, AnalysisError> {
        let Some((name, kind)) = binding else {
            if ast.if_exists() {
                return Ok(Some(Self::Skip(requested)));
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
        let Some(mut table) = context.foreign_table(&name).cloned() else {
            return AnalysisError::raise_unexpected_none("foreign table definition");
        };
        let actions = match ForeignActions::stage(ast, &mut table, context)? {
            Ok(actions) => actions,
            Err(reason) => return Self::reject(context, name, Some(table.id()), reason),
        };
        let mut failures = Vec::new();
        table.bind_expressions(context, &mut failures, actions.column_rename())?;
        if let Some(problem) = failures.into_iter().next() {
            return Self::reject(context, name, Some(table.id()), problem);
        }
        if context.analysis_state().has_problems() || context.parameter_inference_needed() {
            return Ok(Some(Self::Reject(
                name,
                Some(table.id()),
                ForeignAlterProblem::invalid_action(),
            )));
        }
        Ok(Some(Self::Apply(Box::new(table), actions)))
    }
    fn reject(
        context: &mut impl ParseContext,
        name: FullName,
        id: Option<ForeignTableId>,
        reason: ForeignAlterProblem,
    ) -> Result<Option<Self>, AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::query_analysis(
            sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
            &format!("cannot alter foreign table {name}: {reason}"),
        ))?;
        Ok(Some(Self::Reject(name, id, reason)))
    }
}

trait StageForeignCommand {
    fn stage(
        &self,
        table: &mut ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult;
}
impl StageForeignCommand for AlterCommand {
    fn stage(
        &self,
        table: &mut ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        if self.changes_owner() {
            return table.change_owner(self, context);
        }
        if let Some(change) = ActivationChange::from_ast(self) {
            return ForeignAction::activate(change, context, &table.name);
        }
        match self {
            Self::Rename(to) => table.move_to(FullName::from_ast_name(to)?, false, context),
            Self::SetSchema(to) => table.move_to(FullName::from_ast_name(to)?, true, context),
            Self::RenameColumn(old, new) => table.rename_field(old, new),
            Self::Postgres(c) => c.operation().stage_foreign(c, table, context),
            _ => Ok(Err(ForeignAlterProblem::invalid_action())),
        }
    }
}

impl ForeignTableDefinition {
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
            return Ok(Err(ForeignAlterProblem::invalid_owner()));
        }
        self.owner = Some(owner.clone());
        Ok(Ok(ForeignAction::owner(owner)))
    }

    fn move_to(&mut self, to: FullName, moving: bool, context: &impl ParseContext) -> ActionResult {
        let target = TableName::from(self.name.clone());
        let destination = if moving {
            self.name
                .replace_schema(&SchemaName::from(to.name().as_str()))
        } else {
            FullName::new(&None, &self.name.schema().cloned(), to.name())
        };
        if moving && postgres_creation_schema(context, destination.schema()).is_none() {
            return Ok(Err(ForeignAlterProblem::missing_schema(&destination)));
        }
        if !(moving && self.name == destination)
            && (context.object_kind(&destination).is_some()
                || context.get_type_impl(&destination).is_some())
        {
            return Ok(Err(ForeignAlterProblem::duplicate_relation(&destination)));
        }
        self.columns
            .rename_relation(&target, &TableName::from(destination.clone()));
        let old = std::mem::replace(&mut self.name, destination.clone());

        Ok(Ok(ForeignAction::relocate(old, destination)))
    }

    fn rename_field(&mut self, old: &str, new: &str) -> ActionResult {
        let target = TableName::from(self.name.clone());
        let old = ColumnName::from(old);
        let new = ColumnName::from(new);
        let rename = ColumnRename::bind_columns(&target, Some(&self.columns), &old, &new, false)
            .for_foreign(self.id);
        if rename.source().is_none() {
            return Ok(Err(ForeignAlterProblem::missing_column(&old)));
        }
        if !rename.can_apply() {
            return Ok(Err(ForeignAlterProblem::duplicate_column(&new)));
        }
        self.columns.rename_column(&rename);

        self.column_options.rename(&rename);
        for (name, _) in &mut self.storage {
            if *name == old {
                *name = new.clone();
            }
        }
        Ok(Ok(ForeignAction::rename(rename)))
    }
}

pub(in crate::sem) type ActionResult =
    Result<Result<ForeignAction, ForeignAlterProblem>, AnalysisError>;

impl ForeignAction {
    fn rename(rename: ColumnRename) -> Self {
        Self::Rename(Box::new(rename))
    }
    fn add(column: &ColumnDefinition) -> Self {
        Self::Add(Box::new(column.clone()))
    }
    fn check(check: CheckConstraint) -> Self {
        Self::Check(Box::new(check))
    }
    pub(crate) fn setting(setting: AlterObjSubCommand) -> Self {
        Self::Setting(Box::new(setting))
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
        Self::Nullability(name, value)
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
    const fn inheritance(id: DependencyIdentity, attach: bool) -> Self {
        Self::Inheritance(id, attach)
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
    ) -> ActionResult {
        if matches!(change.selector(), ActivationSelector::Rule(_)) {
            return Ok(Err(ForeignAlterProblem::rule_activation()));
        }
        change.resolve_foreign(context, name)?;
        if !change.can_apply() {
            return Ok(Err(ForeignAlterProblem::trigger_activation()));
        }
        Ok(Ok(Self::Activation(change)))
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
        table: &mut ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult;
}
impl ForeignTableOperation for AlterOperation {
    fn stage_foreign(
        self,
        c: &PostgresAlterCommand,
        table: &mut ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let name = ColumnName::from(c.name().as_str());
        match self {
            Self::AddInherit | Self::DropInherit => table.change_parent(c, context),
            Self::AddConstraint => table.add_check(c.definition(), context),
            Self::AlterConstraint => table.checks.change_enforcement(c.definition()),
            Self::DropConstraint | Self::ValidateConstraint => table.checks.change_named(c),
            Self::GenericOptions => ForeignOptionChange::apply_list(c, None, table),
            Self::AlterColumnGenericOptions => {
                ForeignOptionChange::apply_list(c, Some(name), table)
            }
            Self::AlterColumnType => AlterColumnType::stage_foreign(
                &mut table.columns,
                &table.name,
                name,
                c.definition(),
                context,
            ),
            Self::ColumnDefault => AlterObjSubCommand::stage_foreign(
                &mut table.columns,
                &table.name,
                name,
                c.definition(),
                context,
            ),
            Self::SetExpression => GeneratedColumnConstraint::stage_foreign(
                &mut table.columns,
                &table.name,
                name,
                c.definition(),
                context,
            ),
            Self::AddColumn => table.finish_column(c, context),
            Self::DropColumn => table.drop_field(name, c, context),
            Self::SetStorage => table.set_storage(name, c, context),
            Self::SetCompression => Ok(Err(ForeignAlterProblem::compression())),
            _ if ColumnAttributeAction::phase_from_ast_operation(&c.operation()).is_some() => {
                AlterColumnAttributes::stage_foreign(
                    &mut table.columns,
                    &table.name,
                    name,
                    c,
                    context,
                )
            }
            _ => Ok(Err(ForeignAlterProblem::unsupported(c))),
        }
    }
}

impl ForeignOptionChange {
    fn apply_list(
        c: &PostgresAlterCommand,
        column: Option<ColumnName>,
        table: &mut ForeignTableDefinition,
    ) -> ActionResult {
        let AlterDefinition::GenericOptions(options) = c.definition() else {
            return AnalysisError::raise_unexpected_none("foreign options");
        };
        let mut changes = Vec::new();
        for option in options {
            let change = match option.action().foreign_option(column.clone(), option) {
                Ok(v) => v,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = change.apply(table) {
                return Ok(Err(e));
            }
            changes.push(change);
        }

        Ok(Ok(ForeignAction::options(changes)))
    }
}

impl ForeignChecks {
    fn change_enforcement(&mut self, definition: &AlterDefinition) -> ActionResult {
        let AlterDefinition::ConstraintFlags(flags) = definition else {
            return AnalysisError::raise_unexpected_none("constraint flags");
        };
        let Some(check) = self
            .items
            .iter_mut()
            .find(|item| item.name() == flags.name())
        else {
            return Ok(Err(ForeignAlterProblem::missing_constraint(flags.name())));
        };
        let Some(enforced) = flags.enforced() else {
            return Ok(Err(ForeignAlterProblem::check_attribute()));
        };
        if flags.deferrability().is_some() || flags.no_inherit().is_some() {
            return Ok(Err(ForeignAlterProblem::check_attribute()));
        }
        check.set_enforcement(enforced);
        Ok(Ok(ForeignAction::enforcement(
            flags.name().clone(),
            enforced,
        )))
    }
    fn change_named(&mut self, c: &PostgresAlterCommand) -> ActionResult {
        let Some(index) = self.items.iter().position(|check| check.name() == c.name()) else {
            if c.missing_ok() {
                return Ok(Ok(ForeignAction::skip_constraint(c.name().clone())));
            }
            return Ok(Err(ForeignAlterProblem::missing_constraint(c.name())));
        };
        if matches!(c.operation(), AlterOperation::DropConstraint) {
            self.items.remove(index);
            Ok(Ok(ForeignAction::drop_check(c.name().clone())))
        } else {
            self.items[index].set_validated(true);
            Ok(Ok(ForeignAction::validate(c.name().clone())))
        }
    }
    fn add(
        &mut self,
        syntax: &AstConstraint,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<CheckConstraint, AnalysisError> {
        let mut check = CheckConstraint::from_ast_expression(syntax, context, scope, true)?;
        check.bind_foreign_row();
        if !check.name().is_empty()
            && self
                .items
                .iter()
                .any(|previous| previous.name() == check.name())
        {
            check.reject_duplicate_name(context)?;
            return Ok(check);
        }
        self.items.push(check.clone());
        Ok(check)
    }
}

impl ForeignTableDefinition {
    fn change_parent(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::Relation(parent) = c.definition() else {
            return AnalysisError::raise_unexpected_none("parent relation");
        };
        let key = FullName::from_ast_name(parent)?;
        let Some(id) = InheritanceChange::resolve(&key, context) else {
            return Ok(Err(ForeignAlterProblem::missing_parent(&key)));
        };
        let attach = matches!(c.operation(), AlterOperation::AddInherit);
        if self.parents.contains(&id) == attach {
            return Ok(Err(ForeignAlterProblem::inheritance(&key)));
        }
        if attach {
            if let Some(reason) = InheritanceChange::validate_foreign(self, &id, context)? {
                return Ok(Err(ForeignAlterProblem::parent(&key, reason)));
            }
            self.parents.push(id.clone());
        } else {
            self.parents.retain(|p| p != &id);
        }

        Ok(Ok(ForeignAction::inheritance(id, attach)))
    }
    fn add_check(
        &mut self,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::Constraint(syntax) = definition else {
            return AnalysisError::raise_unexpected_none("table constraint");
        };
        if !syntax.is_check() {
            return Ok(Err(ForeignAlterProblem::constraint()));
        }
        let target = TableName::from(self.name.clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            &target,
            None,
        );
        let check = self.checks.add(syntax, context, &scope)?;
        Ok(Ok(ForeignAction::check(check)))
    }
    fn set_storage(
        &mut self,
        name: ColumnName,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = self.columns.get_column_def(&name) else {
            return Ok(Err(ForeignAlterProblem::missing_column(&name)));
        };
        let Some(change) = AlterObjSubCommand::column_setting(c, context, &self.name, column)?
        else {
            return Ok(Err(ForeignAlterProblem::storage(&name)));
        };
        let AlterObjSubCommand::ColumnStorage(_, strategy) = &change else {
            return AnalysisError::raise_unexpected_none("storage strategy");
        };
        self.storage.retain(|(key, _)| key != &name);
        if !strategy.eq_ignore_ascii_case("default") {
            let Some(storage) = TypeStorage::parse(strategy) else {
                return Ok(Err(ForeignAlterProblem::storage_type(strategy)));
            };
            if storage != TypeStorage::Plain
                && let Some(ty) = column.get_type()
                && ty.is_array() == Some(false)
                && let Some(key) = ty.effective_name(context)
                && let Some(definition) = context.get_type_impl(key)
                && let Some(layout) = definition.physical_layout()
                && layout.is_varlena() == Some(false)
            {
                return Ok(Err(ForeignAlterProblem::plain_storage(&name)));
            }
            self.storage.push((name, storage));
        }
        Ok(Ok(ForeignAction::setting(change)))
    }
    fn declare_field(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<ForeignAction>, ForeignAlterProblem>, AnalysisError> {
        let AlterDefinition::Column(column, options) = c.definition() else {
            return AnalysisError::raise_unexpected_none("added column");
        };
        let name = ColumnName::from(column.name().as_str());
        if self.columns.get_column_def(&name).is_some() {
            return Ok(if c.missing_ok() {
                Ok(Some(ForeignAction::skip(name)))
            } else {
                Err(ForeignAlterProblem::duplicate_column(&name))
            });
        }
        if let Some(key) = FdwOption::duplicate_names(options).next() {
            return Ok(Err(ForeignAlterProblem::duplicate_option(key)));
        }
        let declaration =
            ColumnDefinition::declare(column, context, &TableName::from(self.name.clone()))?;
        if declaration.get_type().is_none() {
            return Ok(Err(ForeignAlterProblem::column_type(&name)));
        }
        self.columns.push(&declaration);
        self.column_options.record(&name, options);
        Ok(Ok(None))
    }
    fn finish_column(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = c.definition().as_column() else {
            return AnalysisError::raise_unexpected_none("added column");
        };
        let name = ColumnName::from(column.name().as_str());
        let target = TableName::from(self.name.clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            &target,
            None,
        );
        let Some(def) = self.columns.get_column_mut(&name) else {
            return AnalysisError::raise_unexpected_none("staged column");
        };
        let permitted = def.resolve_foreign_constraints(column, context, &target, &name, &scope)?;
        if !permitted || !def.declaration_can_apply() {
            return Ok(Err(ForeignAlterProblem::declaration(&name)));
        }
        for check in column.constraints().iter().filter(|check| check.is_check()) {
            self.checks.add(check, context, &scope)?;
        }
        Ok(Ok(ForeignAction::add(def)))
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
    fn remove_referencing(
        &mut self,
        id: ForeignTableId,
        names: &[ColumnName],
    ) -> Result<(), AnalysisError> {
        for index in (0..self.items.len()).rev() {
            if ForeignColumnUses::in_expression(self.items[index].expression(), id, names)? {
                self.items.remove(index);
                if index < self.inherited {
                    self.inherited -= 1;
                }
            }
        }
        Ok(())
    }
}
impl ForeignTableDefinition {
    fn drop_field(
        &mut self,
        name: ColumnName,
        c: &PostgresAlterCommand,
        context: &impl ParseContext,
    ) -> ActionResult {
        let binding = self.columns.get_column_def(&name);
        if ColumnDrop::skips_missing(binding, c.missing_ok()) {
            return Ok(Ok(ForeignAction::skip(name)));
        }
        if binding.is_none() {
            return Ok(Err(ForeignAlterProblem::missing_column(&name)));
        }
        let mut names = vec![name.clone()];
        for (key, column) in self.columns.named_columns() {
            if let Some(generation) = column.generated_constraint()
                && ForeignColumnUses::in_expression(generation.expression(), self.id, &names)?
            {
                if !c.cascade() {
                    return Ok(Err(ForeignAlterProblem::dependent_generation(key, &name)));
                }
                names.push(key.clone());
            }
        }
        let targets = names
            .iter()
            .map(|key| DependencyIdentity::foreign_column(self.id, key))
            .collect::<Vec<_>>();
        let Some(removals) = ColumnDrop::plan_columns(
            context,
            &mut DependencyDropAnalysis::default(),
            &targets,
            c.cascade(),
        )?
        else {
            return Ok(Err(ForeignAlterProblem::dependents(&name)));
        };
        self.checks.remove_referencing(self.id, &names)?;
        for key in &names {
            self.columns.remove_column(key);
        }
        self.column_options.remove(&names);
        self.storage.retain(|(key, _)| !names.contains(key));
        Ok(Ok(ForeignAction::drop_columns(names, removals)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ForeignTableInfoRead, ParseContext},
        names::{ColumnName, FullName},
        sem::{AlterForeignTable, ForeignAction, ForeignAlterProblem, SemAst, TypeStorage},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            statements::schema_postgres,
        },
    };
    #[test]
    fn added_options_and_storage_survive_later_actions() -> testresult::TestResult {
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE f(i integer) SERVER srv;
             ALTER FOREIGN TABLE f ADD COLUMN j text OPTIONS (field 'remote_j');
             ALTER FOREIGN TABLE f ALTER COLUMN j OPTIONS (SET field 'new_j');
             ALTER FOREIGN TABLE f ALTER COLUMN j SET STORAGE EXTERNAL;",
            ownership_context(),
        )?;
        let table = context
            .foreign_table(&FullName::with_schema("public", "f"))
            .unwrap();
        assert_eq!(table.column_options().next().unwrap().1[0].value(), "new_j");
        assert_eq!(
            table.column_storage(&ColumnName::from("j")),
            Some(TypeStorage::External)
        );
        Ok(())
    }

    #[test]
    fn dropping_foreign_columns_respects_view_and_generation_dependencies() -> testresult::TestResult
    {
        use crate::context::ViewInfoRead;
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE f(i integer, t text, j integer GENERATED ALWAYS AS (i) STORED) SERVER srv;
             CREATE VIEW v AS SELECT i FROM f;
             ALTER FOREIGN TABLE f RENAME COLUMN i TO n;",
            ownership_context())?;
        let key = FullName::with_schema("public", "f");
        let view = FullName::with_schema("public", "v");
        let retained = context.get_view_impl(&view).unwrap();
        assert_eq!(
            retained
                .ordinary_definition()
                .unwrap()
                .query()
                .result_columns()
                .get_column_at(0)
                .unwrap()
                .expression()
                .unwrap()
                .view_source_column(),
            Some(&ColumnName::from("n"))
        );
        assert_eq!(retained.result_columns().names(), [ColumnName::from("i")]);
        assert_eq!(
            retained
                .ordinary_definition()
                .unwrap()
                .column_lineage()
                .source_column(0),
            Some(&ColumnName::from("n"))
        );
        let context = apply_ownership_sql(context, "ALTER FOREIGN TABLE f DROP COLUMN n RESTRICT")?
            .into_context();
        assert!(!context.problems().is_empty());
        assert!(context.get_view_impl(&view).is_some());
        assert_eq!(
            context.foreign_table(&key).unwrap().columns().names().len(),
            3
        );
        let context = apply_ownership_sql(context, "ALTER FOREIGN TABLE f DROP COLUMN n CASCADE")?
            .into_context();
        assert!(context.get_view_impl(&view).is_none());
        assert_eq!(
            context.foreign_table(&key).unwrap().columns().names(),
            [ColumnName::from("t")]
        );
        Ok(())
    }

    #[test]
    fn bound_actions_survive_column_and_relation_renames() -> testresult::TestResult {
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE f(
                 i integer OPTIONS (field 'original'),
                 k integer OPTIONS (field 'k'),
                 z integer OPTIONS (field 'z'),
                 retained text OPTIONS (field 'last')
             ) SERVER srv;",
            ownership_context(),
        )?;
        let key = FullName::with_schema("public", "f");
        let id = context.foreign_table(&key).unwrap().id();
        let row = context.catalog_type_id(&key).unwrap();
        let (statement, context) = apply_ownership_sql(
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
        assert!(matches!(ordered.next(), Some(ForeignAction::Add(_))));
        assert!(ordered.next().is_none());
        let context = schema_postgres(
            "ALTER FOREIGN TABLE f RENAME COLUMN i TO n;
             ALTER FOREIGN TABLE f ALTER COLUMN n OPTIONS (SET field 'updated');
             ALTER FOREIGN TABLE f ALTER COLUMN k OPTIONS (DROP field);
             ALTER FOREIGN TABLE f DROP COLUMN z;
             ALTER FOREIGN TABLE f RENAME TO moved;",
            context,
        )?;
        let moved = FullName::with_schema("public", "moved");
        assert!(context.foreign_table(&key).is_none());
        assert_eq!(context.catalog_type_id(&moved), Some(row));
        let table = context.foreign_table_by_id(id).unwrap();
        assert_eq!(table.name(), &moved);
        assert_eq!(
            table
                .column_options()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["n", "retained"]
        );
        assert_eq!(
            table.column_options().next().unwrap().1[0].value(),
            "updated"
        );
        Ok(())
    }

    #[test]
    fn foreign_changes_preserve_identity_and_reject_partial_updates() -> testresult::TestResult {
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper; CREATE SERVER srv FOREIGN DATA WRAPPER wrapper; CREATE FOREIGN TABLE f(i integer) SERVER srv;",
            ownership_context(),
        )?;
        let key = FullName::with_schema("public", "f");
        let id = context.foreign_table(&key).unwrap().id();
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
        assert!(
            matches!(*change, AlterForeignTable::Reject(_,Some(target),ForeignAlterProblem::DuplicateOption(ref name)) if target == id && name == "x")
        );
        assert_eq!(context.problems().len(), 1);
        let table = context.foreign_table(&key).unwrap();
        assert_eq!(table.id(), id);
        assert_eq!(table.options()[0].value(), "one");
        assert_eq!(
            table.columns().names(),
            [ColumnName::from("i"), ColumnName::from("j")]
        );
        Ok(())
    }
}
