//! PostgreSQL foreign table actions and staged catalog changes.
use crate::sem::{ForeignTableDefinition, ForeignTableId};
use crate::{
    ast::{
        AlterCommand, AlterRelation, AlterRelationKind, FdwOption,
        ddl::{
            AlterDefinition, AlterOperation, GenericAction, GenericOption, PostgresAlterCommand,
        },
    },
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, SchemaName, TableName},
    sem::{
        ActivationChange, ActivationSelector, AlterColumnType, AlterObjSubCommand, AnalysisError,
        AnalysisProblem, CheckConstraint, ColumnConstraint, ColumnDefinition, ColumnRename,
        DefaultColumnConstraint, GeneratedColumnConstraint, InheritanceChange, Kind,
        OwnerSpecification, ScalarAnalysisContext, SemScalarExpr,
        relation_alteration::AlterPass,
        search_path::{expand_relation_search_path, postgres_creation_schema},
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
    Drop(ColumnName),
    /// Previous and destination names for RENAME or SET SCHEMA.
    Move(FullName, FullName),
    /// Column name change.
    Rename(Box<ColumnRename>),
    /// Analyzed change to a column type.
    Type(Box<AlterColumnType>),
    /// A replacement default or DROP DEFAULT.
    Default(ColumnName, Option<Box<DefaultColumnConstraint>>),
    /// Storage, compression, statistics or column options.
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
        for (index, command) in commands {
            match table.stage(command, context)? {
                Ok(action) => actions.push((index, action)),
                Err(reason) => return Self::reject(context, name, Some(table.id()), reason),
            }
        }
        let mut failures = Vec::new();
        let rename = actions.iter().find_map(|(_, action)| match action {
            ForeignAction::Rename(rename) => Some(rename.as_ref()),
            _ => None,
        });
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
        if matches!(command, AlterCommand::Owner(_))
            || matches!(command,AlterCommand::Postgres(c) if matches!(c.operation(),AlterOperation::Owner))
        {
            let AlterObjSubCommand::ChangeOwner(owner) =
                AlterObjSubCommand::from_ast_owner(command, context)?
            else {
                return AnalysisError::raise_unexpected_none("owner change");
            };
            if !owner.can_apply() {
                return Ok(Err("invalid owner".into()));
            }
            self.owner = Some(owner.clone());
            return Ok(Ok(ForeignAction::Owner(owner)));
        }
        if let Some(mut change) = ActivationChange::from_ast(command) {
            if matches!(change.selector(), ActivationSelector::Rule(_)) {
                return Ok(Err("rules are not supported on foreign tables".into()));
            }
            change.resolve_foreign(context, &self.name)?;
            if !change.can_apply() {
                return Ok(Err("trigger activation failed".into()));
            }
            return Ok(Ok(ForeignAction::Activation(change)));
        }
        let target = TableName::from(self.name.clone());
        if let AlterCommand::Rename(to) | AlterCommand::SetSchema(to) = command {
            let to = FullName::from_ast_name(to)?;
            let moving = matches!(command, AlterCommand::SetSchema(_));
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
            return Ok(Ok(ForeignAction::Move(old, destination)));
        }
        if let AlterCommand::RenameColumn(old, new) = command {
            let old = ColumnName::from(old.as_str());
            let new = ColumnName::from(new.as_str());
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
            return Ok(Ok(ForeignAction::Rename(Box::new(rename))));
        }
        let AlterCommand::Postgres(c) = command else {
            return Ok(Err(format!(
                "unimplemented foreign table action {command:?}"
            )));
        };
        match c.operation() {
            AlterOperation::AddInherit
            | AlterOperation::DropInherit
            | AlterOperation::AddConstraint
            | AlterOperation::DropConstraint
            | AlterOperation::AlterConstraint
            | AlterOperation::ValidateConstraint => self.stage_constraint(c, context),
            AlterOperation::GenericOptions
            | AlterOperation::AlterColumnGenericOptions
            | AlterOperation::AlterColumnType
            | AlterOperation::SetExpression
            | AlterOperation::ColumnDefault => self.stage_value(c, context),
            AlterOperation::AddColumn | AlterOperation::DropColumn => self.stage_column(c, context),
            _ => self.stage_attribute(c, context),
        }
    }
    fn stage_constraint(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<ForeignAction, String>, AnalysisError> {
        let target = TableName::from(self.name.clone());
        match (c.operation(), c.definition()) {
            (
                AlterOperation::AddInherit | AlterOperation::DropInherit,
                AlterDefinition::Relation(parent),
            ) => {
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
            (AlterOperation::AddConstraint, AlterDefinition::Constraint(syntax))
                if syntax.is_check() =>
            {
                let scope = ScalarAnalysisContext::declared_columns(
                    Cow::Owned(self.columns.check_scope_columns()),
                    &target,
                    None,
                );
                let mut check =
                    CheckConstraint::from_ast_expression(syntax, context, &scope, true)?;
                check.bind_foreign_row();
                self.checks.items.push(check.clone());
                Ok(Ok(ForeignAction::Check(Box::new(check))))
            }
            (AlterOperation::AlterConstraint, AlterDefinition::ConstraintFlags(flags)) => {
                let Some(check) = self
                    .checks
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
            (AlterOperation::DropConstraint | AlterOperation::ValidateConstraint, _) => {
                let Some(index) = self
                    .checks
                    .items
                    .iter()
                    .position(|check| check.name() == c.name())
                else {
                    if c.missing_ok() {
                        return Ok(Ok(ForeignAction::SkipConstraint(c.name().clone())));
                    }
                    return Ok(Err(format!("constraint {} does not exist", c.name())));
                };
                if matches!(c.operation(), AlterOperation::DropConstraint) {
                    self.checks.items.remove(index);
                    Ok(Ok(ForeignAction::DropCheck(c.name().clone())))
                } else {
                    self.checks.items[index].set_validated(true);
                    Ok(Ok(ForeignAction::Validate(c.name().clone())))
                }
            }
            _ => Ok(Err(format!(
                "unsupported foreign table operation {:?}",
                c.operation()
            ))),
        }
    }
    fn stage_value(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<ForeignAction, String>, AnalysisError> {
        let target = TableName::from(self.name.clone());
        let name = ColumnName::from(c.name().as_str());
        match (c.operation(), c.definition()) {
            (
                AlterOperation::GenericOptions | AlterOperation::AlterColumnGenericOptions,
                AlterDefinition::GenericOptions(options),
            ) => {
                let column = if matches!(c.operation(), AlterOperation::AlterColumnGenericOptions) {
                    Some(name)
                } else {
                    None
                };
                let mut changes = Vec::new();
                for option in options {
                    let change = match ForeignOptionChange::analyze(column.clone(), option) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = change.apply(self) {
                        return Ok(Err(e));
                    }
                    changes.push(change);
                }
                Ok(Ok(ForeignAction::Options(changes)))
            }
            (AlterOperation::AlterColumnType, AlterDefinition::ColumnType(syntax)) => {
                let change = AlterColumnType::from_ast(
                    syntax,
                    context,
                    &target,
                    Some((&self.columns, None)),
                    &name,
                    false,
                    false,
                )?;
                if !change.is_valid() {
                    return Ok(Err(format!("invalid type change for {name}")));
                }
                let Some(column) = self.columns.get_column_mut(&name) else {
                    return Ok(Err(format!("column {name} does not exist")));
                };
                column.apply_type_change(&change);
                Ok(Ok(ForeignAction::Type(Box::new(change))))
            }
            (AlterOperation::SetExpression, AlterDefinition::Expression(expr)) => {
                let scope = ScalarAnalysisContext::declared_columns(
                    Cow::Owned(self.columns.check_scope_columns()),
                    &target,
                    None,
                );
                let Some(column) = self.columns.get_column_mut(&name) else {
                    return Ok(Err(format!("column {name} does not exist")));
                };
                let Some(previous) = column.generated_constraint() else {
                    return Ok(Err(format!("column {name} is not generated")));
                };
                let value = SemScalarExpr::from_ast_in(expr, context, &scope)?;
                let generation =
                    GeneratedColumnConstraint::new(&target, &name, value, previous.mode().cloned());
                column.drop_generation_expression();
                column.push_constraint(ColumnConstraint::generated(generation.clone()));
                Ok(Ok(ForeignAction::Generation(name, Box::new(generation))))
            }
            (AlterOperation::ColumnDefault, definition) => {
                let Some(column) = self.columns.get_column_mut(&name) else {
                    return Ok(Err(format!("column {name} does not exist")));
                };
                if column.default_target_problem().is_some() {
                    return Ok(Err(format!("cannot change default for {name}")));
                }
                let default = match definition {
                    AlterDefinition::None => None,
                    AlterDefinition::Expression(expr) => {
                        let value = DefaultColumnConstraint::from_ast_expression(
                            context, &target, &name, expr,
                        )?;
                        if ColumnDefinition::default_expression_problem(
                            column.get_type(),
                            context,
                            value.expr(),
                        )?
                        .is_some()
                        {
                            return Ok(Err(format!("invalid default for {name}")));
                        }
                        Some(value)
                    }
                    _ => return AnalysisError::raise_unexpected_none("column default expression"),
                };
                column.replace_default(default.clone());
                Ok(Ok(ForeignAction::Default(name, default.map(Box::new))))
            }
            _ => Ok(Err(format!(
                "unsupported foreign table operation {:?}",
                c.operation()
            ))),
        }
    }
    fn stage_column(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<ForeignAction, String>, AnalysisError> {
        let target = TableName::from(self.name.clone());
        let name = ColumnName::from(c.name().as_str());
        match (c.operation(), c.definition()) {
            (AlterOperation::AddColumn, AlterDefinition::Column(column)) => {
                let name = ColumnName::from(column.name().as_str());
                if self.columns.get_column_def(&name).is_some() {
                    return Ok(if c.missing_ok() {
                        Ok(ForeignAction::Skip(name))
                    } else {
                        Err(format!("column {name} already exists"))
                    });
                }
                let Some(ty) = ColumnDefinition::type_from_ast(column, context, &target, &name)?
                else {
                    return Ok(Err(format!("invalid type for column {name}")));
                };
                let mut def =
                    ColumnDefinition::new(&Some(name.clone()), Some(&ty), column.not_null(), &[]);
                ColumnDefinition::retain_ast_declaration(column, context, &mut def)?;
                let scope = ScalarAnalysisContext::declared_columns(
                    Cow::Owned(
                        self.columns
                            .check_scope_columns()
                            .with_declared_column(&def),
                    ),
                    &target,
                    None,
                );
                ColumnDefinition::resolve_constraints_in(
                    column,
                    context,
                    &target,
                    &name,
                    &mut def,
                    Some(&scope),
                )?;
                def.validate_added_default(context, &target)?;
                if !def.permits_foreign_declaration() || !def.declaration_can_apply() {
                    return Ok(Err(format!("invalid declaration for column {name}")));
                }
                for check in column.constraints().iter().filter(|check| check.is_check()) {
                    self.checks.items.push(CheckConstraint::from_ast_expression(
                        check, context, &scope, true,
                    )?);
                }
                self.columns.push(&def);
                Ok(Ok(ForeignAction::Add(Box::new(def))))
            }
            (AlterOperation::DropColumn, _) => {
                if self.columns.get_column_def(&name).is_none() {
                    return Ok(if c.missing_ok() {
                        Ok(ForeignAction::Skip(name))
                    } else {
                        Err(format!("column {name} does not exist"))
                    });
                }
                self.columns.remove_column(&name);
                self.column_options.retain(|(key, _)| key != &name);
                Ok(Ok(ForeignAction::Drop(name)))
            }
            _ => Ok(Err(format!(
                "unsupported foreign table operation {:?}",
                c.operation()
            ))),
        }
    }
    fn stage_attribute(
        &mut self,
        c: &PostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Result<ForeignAction, String>, AnalysisError> {
        let target = TableName::from(self.name.clone());
        let name = ColumnName::from(c.name().as_str());
        match (c.operation(), c.definition()) {
            (
                AlterOperation::SetStorage
                | AlterOperation::SetCompression
                | AlterOperation::SetStatistics
                | AlterOperation::SetOptions
                | AlterOperation::ResetOptions
                | AlterOperation::DropExpression,
                _,
            ) => {
                let Some(column) = self.columns.get_column_mut(&name) else {
                    return Ok(Err(format!("column {name} does not exist")));
                };
                if matches!(c.operation(), AlterOperation::DropExpression)
                    && !column.has_generation()
                {
                    return Ok(if c.missing_ok() {
                        Ok(ForeignAction::Skip(name))
                    } else {
                        Err(format!("column {name} is not generated"))
                    });
                }
                let Some(change) =
                    AlterObjSubCommand::column_setting(c, context, &self.name, column)?
                else {
                    return Ok(Err(format!("invalid setting for {name}")));
                };
                if let AlterObjSubCommand::ColumnAttributes(attributes) = &change {
                    attributes.action().apply(&target, column);
                }
                Ok(Ok(ForeignAction::Setting(Box::new(change))))
            }
            (AlterOperation::SetNotNull | AlterOperation::DropNotNull, _) => {
                let Some(column) = self.columns.get_column_mut(&name) else {
                    return Ok(Err(format!("column {name} does not exist")));
                };
                let required = matches!(c.operation(), AlterOperation::SetNotNull);
                column.apply_attribute_nullability(&target, required);
                Ok(Ok(ForeignAction::Nullability(name, required)))
            }
            _ => Ok(Err(format!(
                "unsupported foreign table operation {:?}",
                c.operation()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ForeignTableInfoRead, ParseContext},
        names::{ColumnName, FullName},
        sem::{AlterForeignTable, ForeignAction, SemAst},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            statements::schema_postgres,
        },
    };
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
