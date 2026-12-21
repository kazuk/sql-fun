//! PostgreSQL foreign table actions and staged catalog changes.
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
        ColumnCollection, ColumnConstraint, ColumnDefinition, ColumnRename,
        DefaultColumnConstraint, GeneratedColumnConstraint, InheritanceChange, Kind,
        OwnerSpecification, ScalarAnalysisContext, SemScalarExpr, TypeStorage,
        relation_alteration::AlterPass,
        search_path::{expand_relation_search_path, postgres_creation_schema},
        traversal::SemanticVisitor,
    },
};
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

impl ForeignOptionChange {
    pub(super) fn analyze(
        column: Option<ColumnName>,
        option: &GenericOption,
    ) -> Result<Self, String> {
        let name = option.name();
        let value = || {
            option
                .value()
                .as_deref()
                .map(|v| FdwOption::new(name, v))
                .ok_or_else(|| format!("missing value for option {name}"))
        };
        Ok(match option.action() {
            GenericAction::Add | GenericAction::Unspecified => Self::Add(column, value()?),
            GenericAction::Set => Self::Set(column, value()?),
            GenericAction::Drop => Self::Drop(column, name.clone()),
        })
    }

    pub(super) fn apply(&self, table: &mut ForeignTableDefinition) -> Result<(), String> {
        let (column, name) = match self {
            Self::Add(c, v) | Self::Set(c, v) => (c, v.name()),
            Self::Drop(c, n) => (c, n.as_str()),
        };
        let options = if let Some(column) = column {
            if table.columns.get_column_def(column).is_none() {
                return Err(format!("column {column} does not exist"));
            }
            let index = table
                .column_options
                .iter()
                .position(|(key, _)| key == column)
                .unwrap_or_else(|| {
                    table.column_options.push((column.clone(), Vec::new()));
                    table.column_options.len() - 1
                });
            &mut table.column_options[index].1
        } else {
            &mut table.options
        };
        match (self, options.iter().position(|v| v.name() == name)) {
            (Self::Add(_, value), None) => options.push(value.clone()),
            (Self::Add(..), Some(_)) => return Err(format!("option {name} already exists")),
            (Self::Set(_, value), Some(i)) => options[i] = value.clone(),
            (Self::Drop(..), Some(i)) => {
                options.remove(i);
            }
            (_, None) => return Err(format!("option {name} does not exist")),
        }
        table
            .column_options
            .retain(|(_, values)| !values.is_empty());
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

/// Result of resolving and staging a foreign table change.
#[derive(Clone, Debug)]
pub enum AlterForeignTable {
    /// Complete replacement definition with its original identity.
    Apply(Box<ForeignTableDefinition>, Vec<ForeignAction>),
    /// Missing target with IF EXISTS.
    Skip(FullName),
    /// Failed statement, with any bound target and the failure reason.
    Reject(FullName, Option<ForeignTableId>, String),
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
            return Self::reject(context, requested, None, "relation does not exist".into());
        };
        if !matches!(kind, Kind::ForeignTable) {
            return Self::reject(
                context,
                name,
                None,
                "relation is not a foreign table".into(),
            );
        }
        let Some(mut table) = context.foreign_table(&name).cloned() else {
            return AnalysisError::raise_unexpected_none("foreign table definition");
        };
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
                    Err(reason) => return Self::reject(context, name, Some(table.id()), reason),
                }
            } else if AlterPass::postgres(command) < AlterPass::Declare {
                match table.stage(command, context)? {
                    Ok(action) => actions.push((index, action)),
                    Err(reason) => return Self::reject(context, name, Some(table.id()), reason),
                }
            } else {
                pending.push((index, command));
            }
        }
        for (index, command) in pending {
            match table.stage(command, context)? {
                Ok(action) => actions.push((index, action)),
                Err(reason) => return Self::reject(context, name, Some(table.id()), reason),
            }
        }
        let mut failures = Vec::new();
        let rename = actions
            .iter()
            .find_map(|(_, action)| action.column_rename());
        table.bind_expressions(context, &mut failures, rename)?;
        if !failures.is_empty() {
            return Self::reject(context, name, Some(table.id()), failures.join(", "));
        }
        if context.analysis_state().has_problems() || context.parameter_inference_needed() {
            return Ok(Some(Self::Reject(
                name,
                Some(table.id()),
                "invalid foreign table action".into(),
            )));
        }
        actions.sort_by_key(|(index, _)| *index);
        Ok(Some(Self::Apply(
            Box::new(table),
            actions.into_iter().map(|(_, a)| a).collect(),
        )))
    }
    fn reject(
        context: &mut impl ParseContext,
        name: FullName,
        id: Option<ForeignTableId>,
        reason: String,
    ) -> Result<Option<Self>, AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::query_analysis(
            sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
            &format!("cannot alter foreign table {name}: {reason}"),
        ))?;
        Ok(Some(Self::Reject(name, id, reason)))
    }
}

impl ForeignTableDefinition {
    fn stage(
        &mut self,
        command: &AlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<ForeignAction, String>, AnalysisError> {
        if command.changes_owner() {
            return self.change_owner(command, context);
        }
        if let Some(change) = ActivationChange::from_ast(command) {
            return ForeignAction::activate(change, context, &self.name);
        }
        if let AlterCommand::Rename(to) | AlterCommand::SetSchema(to) = command {
            return self.move_to(
                FullName::from_ast_name(to)?,
                matches!(command, AlterCommand::SetSchema(_)),
                context,
            );
        }
        if let AlterCommand::RenameColumn(old, new) = command {
            return self.rename_field(old, new);
        }
        let AlterCommand::Postgres(c) = command else {
            return Ok(Err("invalid foreign table action".into()));
        };
        ForeignAction::from_postgres(c, self, context)
    }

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
            return Ok(Err("invalid owner".into()));
        }
        self.owner = Some(owner.clone());
        Ok(Ok(ForeignAction::Owner(owner)))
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
            return Ok(Err(format!("missing destination schema for {destination}")));
        }
        if !(moving && self.name == destination)
            && (context.object_kind(&destination).is_some()
                || context.get_type_impl(&destination).is_some())
        {
            return Ok(Err(format!("destination {destination} already exists")));
        }
        self.columns
            .rename_relation(&target, &TableName::from(destination.clone()));
        let old = std::mem::replace(&mut self.name, destination.clone());

        Ok(Ok(ForeignAction::Move(old, destination)))
    }

    fn rename_field(&mut self, old: &str, new: &str) -> ActionResult {
        let target = TableName::from(self.name.clone());
        let old = ColumnName::from(old);
        let new = ColumnName::from(new);
        let Some(column) = self.columns.get_column_def(&old) else {
            return Ok(Err(format!("column {old} does not exist")));
        };
        if self.columns.get_column_def(&new).is_some() {
            return Ok(Err(format!("column {new} already exists")));
        }
        let rename = ColumnRename::new(&target, &old, Some(column), &new, true, false);
        self.columns.rename_column(&rename);

        for (name, _) in &mut self.column_options {
            if *name == old {
                *name = new.clone()
            }
        }

        for (name, _) in &mut self.storage {
            if *name == old {
                *name = new.clone();
            }
        }
        Ok(Ok(ForeignAction::Rename(Box::new(rename))))
    }
}

type ActionResult = Result<Result<ForeignAction, String>, AnalysisError>;

impl ForeignAction {
    fn activate(
        mut change: ActivationChange,
        context: &mut impl ParseContext,
        name: &FullName,
    ) -> ActionResult {
        if matches!(change.selector(), ActivationSelector::Rule(_)) {
            return Ok(Err("rules are not supported on foreign tables".into()));
        }
        change.resolve_foreign(context, name)?;
        if !change.can_apply() {
            return Ok(Err("trigger activation failed".into()));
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
    fn from_postgres(
        c: &PostgresAlterCommand,
        table: &mut ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let name = ColumnName::from(c.name().as_str());
        match c.operation() {
            AlterOperation::AddInherit | AlterOperation::DropInherit => {
                table.change_parent(c, context)
            }
            AlterOperation::AddConstraint => table.add_check(c.definition(), context),
            AlterOperation::AlterConstraint => table.checks.change_enforcement(c.definition()),
            AlterOperation::DropConstraint | AlterOperation::ValidateConstraint => {
                table.checks.change_named(c)
            }
            AlterOperation::GenericOptions => ForeignOptionChange::apply_list(c, None, table),
            AlterOperation::AlterColumnGenericOptions => {
                ForeignOptionChange::apply_list(c, Some(name), table)
            }
            AlterOperation::AlterColumnType => Self::change_type(
                &mut table.columns,
                &table.name,
                name,
                c.definition(),
                context,
            ),
            AlterOperation::ColumnDefault => Self::change_default(
                &mut table.columns,
                &table.name,
                name,
                c.definition(),
                context,
            ),
            AlterOperation::SetExpression => Self::change_generation(
                &mut table.columns,
                &table.name,
                name,
                c.definition(),
                context,
            ),
            AlterOperation::AddColumn => table.finish_column(c, context),
            AlterOperation::DropColumn => table.drop_field(name, c, context),
            AlterOperation::SetStorage => table.set_storage(name, c, context),
            AlterOperation::SetCompression => Ok(Err(
                "SET COMPRESSION is not supported on foreign tables".into(),
            )),
            _ if ColumnAttributeAction::phase_from_ast_operation(&c.operation()).is_some() => {
                Self::change_attribute(&mut table.columns, &table.name, name, c, context)
            }
            _ => Ok(Err(format!(
                "unsupported foreign table operation {:?}",
                c.operation()
            ))),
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
            let change = match Self::analyze(column.clone(), option) {
                Ok(v) => v,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = change.apply(table) {
                return Ok(Err(e));
            }
            changes.push(change);
        }

        Ok(Ok(ForeignAction::Options(changes)))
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
            return Ok(Err(format!("constraint {} does not exist", flags.name())));
        };
        let Some(enforced) = flags.enforced() else {
            return Ok(Err("invalid CHECK attribute".into()));
        };
        if flags.deferrability().is_some() || flags.no_inherit().is_some() {
            return Ok(Err("invalid CHECK attribute".into()));
        }
        check.set_enforcement(enforced);
        Ok(Ok(ForeignAction::Enforcement(
            flags.name().clone(),
            enforced,
        )))
    }
    fn change_named(&mut self, c: &PostgresAlterCommand) -> ActionResult {
        let Some(index) = self.items.iter().position(|check| check.name() == c.name()) else {
            if c.missing_ok() {
                return Ok(Ok(ForeignAction::SkipConstraint(c.name().clone())));
            }
            return Ok(Err(format!("constraint {} does not exist", c.name())));
        };
        if matches!(c.operation(), AlterOperation::DropConstraint) {
            self.items.remove(index);
            Ok(Ok(ForeignAction::DropCheck(c.name().clone())))
        } else {
            self.items[index].set_validated(true);
            Ok(Ok(ForeignAction::Validate(c.name().clone())))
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
            return Ok(Err(format!("missing parent {key}")));
        };
        let attach = matches!(c.operation(), AlterOperation::AddInherit);
        if self.parents.contains(&id) == attach {
            return Ok(Err(format!("invalid inheritance change for {key}")));
        }
        if attach {
            if let Some(reason) = InheritanceChange::validate_foreign(self, &id, context)? {
                return Ok(Err(reason));
            }
            self.parents.push(id.clone());
        } else {
            self.parents.retain(|p| p != &id);
        }

        Ok(Ok(ForeignAction::Inheritance(id, attach)))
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
            return Ok(Err("invalid constraint on foreign table".into()));
        }
        let target = TableName::from(self.name.clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            &target,
            None,
        );
        let check = self.checks.add(syntax, context, &scope)?;
        Ok(Ok(ForeignAction::Check(Box::new(check))))
    }
    fn set_storage(
        &mut self,
        name: ColumnName,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = self.columns.get_column_def(&name) else {
            return Ok(Err(format!("column {name} does not exist")));
        };
        let Some(change) = AlterObjSubCommand::column_setting(c, context, &self.name, column)?
        else {
            return Ok(Err(format!("invalid storage for {name}")));
        };
        let AlterObjSubCommand::ColumnStorage(_, strategy) = &change else {
            return AnalysisError::raise_unexpected_none("storage strategy");
        };
        self.storage.retain(|(key, _)| key != &name);
        if !strategy.eq_ignore_ascii_case("default") {
            let Some(storage) = TypeStorage::parse(strategy) else {
                return Ok(Err(format!("invalid storage type {strategy}")));
            };
            if storage != TypeStorage::Plain
                && let Some(ty) = column.get_type()
                && ty.is_array() == Some(false)
                && let Some(key) = ty.effective_name(context)
                && let Some(definition) = context.get_type_impl(key)
                && let Some(layout) = definition.physical_layout()
                && layout.is_varlena() == Some(false)
            {
                return Ok(Err(format!("column {name} requires plain storage")));
            }
            self.storage.push((name, storage));
        }
        Ok(Ok(ForeignAction::Setting(Box::new(change))))
    }
    fn declare_field(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<ForeignAction>, String>, AnalysisError> {
        let AlterDefinition::Column(column, options) = c.definition() else {
            return AnalysisError::raise_unexpected_none("added column");
        };
        let name = ColumnName::from(column.name().as_str());
        if self.columns.get_column_def(&name).is_some() {
            return Ok(if c.missing_ok() {
                Ok(Some(ForeignAction::Skip(name)))
            } else {
                Err(format!("column {name} already exists"))
            });
        }
        if let Some(key) = FdwOption::duplicate_names(options).next() {
            return Ok(Err(format!("duplicate option {key}")));
        }
        let declaration =
            ColumnDefinition::declare(column, context, &TableName::from(self.name.clone()))?;
        if declaration.get_type().is_none() {
            return Ok(Err(format!("invalid type for column {name}")));
        }
        self.columns.push(&declaration);
        self.record_column_options(&name, options);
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
        let mut failures = Vec::new();
        def.resolve_foreign_constraints(column, context, &target, &name, &scope, &mut failures)?;
        if !failures.is_empty() || !def.declaration_can_apply() {
            return Ok(Err(format!("invalid declaration for column {name}")));
        }
        for check in column.constraints().iter().filter(|check| check.is_check()) {
            self.checks.add(check, context, &scope)?;
        }
        Ok(Ok(ForeignAction::Add(Box::new(def.clone()))))
    }
}

impl ForeignAction {
    fn change_type(
        columns: &mut ColumnCollection,
        relation: &FullName,
        name: ColumnName,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::ColumnType(syntax) = definition else {
            return AnalysisError::raise_unexpected_none("type declaration");
        };
        let target = TableName::from(relation.clone());
        let change = AlterColumnType::from_ast(
            syntax,
            context,
            &target,
            Some((columns, None)),
            &name,
            false,
            false,
        )?;
        if !change.is_valid() {
            return Ok(Err(format!("invalid type change for {name}")));
        }
        let Some(column) = columns.get_column_mut(&name) else {
            return Ok(Err(format!("column {name} does not exist")));
        };
        column.apply_type_change(&change);

        Ok(Ok(Self::Type(Box::new(change))))
    }
    fn change_generation(
        columns: &mut ColumnCollection,
        relation: &FullName,
        name: ColumnName,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let AlterDefinition::Expression(expr) = definition else {
            return AnalysisError::raise_unexpected_none("generation expression");
        };
        let target = TableName::from(relation.clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(columns.check_scope_columns()),
            &target,
            None,
        );
        let Some(column) = columns.get_column_mut(&name) else {
            return Ok(Err(format!("column {name} does not exist")));
        };
        let Some(previous) = column.generated_constraint() else {
            return Ok(Err(format!("column {name} is not generated")));
        };
        let generation = GeneratedColumnConstraint::resolve_in(
            context,
            &target,
            &name,
            expr,
            previous.mode().cloned(),
            &scope,
        )?;
        column.drop_generation_expression();
        column.push_constraint(ColumnConstraint::generated(generation.clone()));

        Ok(Ok(Self::Generation(name, Box::new(generation))))
    }
    fn change_default(
        columns: &mut ColumnCollection,
        relation: &FullName,
        name: ColumnName,
        definition: &AlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = columns.get_column_mut(&name) else {
            return Ok(Err(format!("column {name} does not exist")));
        };
        let expr = if let AlterDefinition::Expression(expr) = definition {
            Some(expr)
        } else {
            None
        };
        let change = AlterObjSubCommand::default_for_column(
            context,
            &TableName::from(relation.clone()),
            name.clone(),
            column,
            expr,
        )?;
        let default = if let AlterObjSubCommand::SetTableColumnDefault(value) = change {
            Some(value)
        } else if matches!(change, AlterObjSubCommand::DropColumnDefault(_)) {
            None
        } else {
            return Ok(Err(format!("invalid default for {name}")));
        };
        column.replace_default(default.as_deref().cloned());
        Ok(Ok(Self::Default(name, default)))
    }
    fn change_attribute(
        columns: &mut ColumnCollection,
        relation: &FullName,
        name: ColumnName,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = columns.get_column_mut(&name) else {
            return Ok(Err(format!("column {name} does not exist")));
        };
        let action = ColumnAttributeAction::from_ast_operation(
            &c.operation(),
            c.definition(),
            c.missing_ok(),
        )?;
        let mut problems = Vec::new();
        let binding = action.bind_definition(c, None, column, &name, context, &mut problems)?;
        let change = AlterColumnAttributes::new(&name, &binding, &action, &problems);
        if !change.can_apply() {
            return Ok(Err(format!("invalid column attribute for {name}")));
        }
        if change.skips_missing_expression() {
            return Ok(Ok(Self::Skip(name)));
        }
        action.apply(&TableName::from(relation.clone()), column);
        if let Some(value) = action.not_null_value() {
            return Ok(Ok(Self::Nullability(name, value)));
        }
        Ok(Ok(Self::Setting(Box::new(
            AlterObjSubCommand::column_attributes(&change),
        ))))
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
        if self.columns.get_column_def(&name).is_none() {
            return Ok(if c.missing_ok() {
                Ok(ForeignAction::Skip(name))
            } else {
                Err(format!("column {name} does not exist"))
            });
        }
        let mut names = vec![name.clone()];
        for (key, column) in self.columns.named_columns() {
            if let Some(generation) = column.generated_constraint()
                && ForeignColumnUses::in_expression(generation.expression(), self.id, &names)?
            {
                if !c.cascade() {
                    return Ok(Err(format!("generated column {key} depends on {name}")));
                }
                names.push(key.clone());
            }
        }
        let targets = names
            .iter()
            .map(|key| DependencyIdentity::ForeignColumn(self.id, key.clone()))
            .collect::<Vec<_>>();
        let Ok(removals) =
            DependencyDropAnalysis::default().resolve_all(context, &targets, c.cascade())?
        else {
            return Ok(Err(format!("other objects depend on column {name}")));
        };
        self.checks.remove_referencing(self.id, &names)?;
        for key in &names {
            self.columns.remove_column(key);
        }
        self.column_options.retain(|(key, _)| !names.contains(key));
        self.storage.retain(|(key, _)| !names.contains(key));
        Ok(Ok(ForeignAction::Drop(names, removals)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ForeignTableInfoRead, ParseContext},
        names::{ColumnName, FullName},
        sem::{AlterForeignTable, ForeignAction, SemAst, TypeStorage},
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
        assert_eq!(table.column_options()[0].1[0].value(), "new_j");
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
        let context=schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE f(i integer, t text, j integer GENERATED ALWAYS AS (i) STORED) SERVER srv;
             ALTER FOREIGN TABLE f RENAME COLUMN i TO n;
             CREATE VIEW v AS SELECT n FROM f;",
            ownership_context())?;
        let key = FullName::with_schema("public", "f");
        let view = FullName::with_schema("public", "v");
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
             CREATE FOREIGN TABLE f(i integer OPTIONS (field 'original')) SERVER srv;",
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
        assert!(matches!(
            actions.as_slice(),
            [ForeignAction::Options(_), ForeignAction::Add(_)]
        ));
        let context = schema_postgres(
            "ALTER FOREIGN TABLE f RENAME COLUMN i TO n;
             ALTER FOREIGN TABLE f ALTER COLUMN n OPTIONS (SET field 'updated');
             ALTER FOREIGN TABLE f RENAME TO moved;",
            context,
        )?;
        let moved = FullName::with_schema("public", "moved");
        assert!(context.foreign_table(&key).is_none());
        assert_eq!(context.catalog_type_id(&moved), Some(row));
        let table = context.foreign_table_by_id(id).unwrap();
        assert_eq!(table.name(), &moved);
        assert_eq!(table.column_options()[0].0, ColumnName::from("n"));
        assert_eq!(table.column_options()[0].1[0].value(), "updated");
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
        let context = apply_ownership_sql(
            context,
            "ALTER FOREIGN TABLE f DROP COLUMN i, OPTIONS (ADD x 'two')",
        )?
        .into_context();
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
