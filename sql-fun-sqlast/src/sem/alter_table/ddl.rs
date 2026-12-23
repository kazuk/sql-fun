//! Analysis owned by the semantic definitions in this module.

use crate::sem::ColumnCollection;
use crate::sem::{ForeignAction, ForeignAlterProblem, create_foreign_table::ActionResult};
use crate::{
    ast::{
        AlterCommand as AstAlterCommand, AlterRelation as AstAlterRelation,
        AlterRelationKind as AstAlterRelationKind, Column as AstColumn, Dialect as AstDialect,
        Expr as AstExpr, Name as AstName, TableConstraint as AstTableConstraint,
        ddl::{
            AlterDefinition as AstAlterDefinition, AlterOperation as AstAlterOperation,
            PostgresAlterCommand as AstPostgresAlterCommand,
        },
    },
    context::ParseContext,
    names::{ColumnName, FullName, LocalName, SchemaName, TableName},
    sem::{
        AccessMethodDefinition, AlterColumnAttributes, AlterConstraint, AlterObjSubCommand,
        AlterTable, AlterView, AnalysisError, AnalysisProblem, ColumnAddition,
        ColumnAttributeAction, ColumnAttributeBinding, ColumnDefinition, ColumnDrop, ColumnRename,
        Constraint, CreateTable, DefaultColumnConstraint, FromClause, IndexStorageChange,
        IndexStorageParameter, OwnerSpecification, ResolutionFailure, ScalarAnalysisContext,
        SemScalarExpr, SourcePathWithSpan, ViewAlterRejection, ViewLike, WithClause,
        problem::{IndexProblem, IndexProblemKind, ViewProblem},
        search_path::expand_relation_search_path,
    },
};

impl AlterObjSubCommand {
    pub(crate) fn stage_foreign(
        columns: &mut ColumnCollection,
        relation: &FullName,
        name: ColumnName,
        definition: &AstAlterDefinition,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = columns.get_column_mut(&name) else {
            return Ok(Err(ForeignAlterProblem::missing_column(&name)));
        };
        let expr = if let AstAlterDefinition::Expression(expr) = definition {
            Some(expr)
        } else {
            None
        };
        let change = Self::default_for_column(
            context,
            &TableName::from(relation.clone()),
            name.clone(),
            column,
            expr,
        )?;
        let Some(default) = change.apply_default_to(column) else {
            return Ok(Err(ForeignAlterProblem::default_value(&name)));
        };
        Ok(Ok(ForeignAction::column_default(name, default)))
    }
}
impl AlterObjSubCommand {
    fn table_method(name: &str, context: &mut impl ParseContext) -> Result<Self, AnalysisError> {
        let method = if name.is_empty() {
            if context.postgres_version().is_some_and(|v| v.major() < 17) {
                Err("SET ACCESS METHOD DEFAULT requires PostgreSQL 17 or later".to_owned())
            } else {
                Ok(None)
            }
        } else {
            AccessMethodDefinition::resolve_table_method(Some(name), context)
        };
        if let Err(message) = &method {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                message,
            ))?;
        }
        Ok(Self::SetAccessMethod(method))
    }

    fn storage_parameters(
        ast: &AstPostgresAlterCommand,
        reset: bool,
    ) -> Result<Self, AnalysisError> {
        let parameters = IndexStorageParameter::from_ast_definition_list(ast.definition())?;
        Ok(Self::Storage(IndexStorageChange::new(reset, &parameters)))
    }

    #[cfg(test)]
    pub(crate) fn from_ast_and_report<TContext: ParseContext>(
        ast: &AstAlterCommand,
        mut context: TContext,
        table: &TableName,
    ) -> Result<(Self, TContext), AnalysisError> {
        context.begin_parameter_type_analysis();
        let result = Self::from_ast(ast, &mut context, table);
        let command = context.finish_analysis(result)?;
        Ok((command, context))
    }

    pub(crate) fn from_ast_owner(
        ast: &AstAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        match ast {
            AstAlterCommand::Postgres(command) => Self::from_ast_postgres_owner(command, context),
            AstAlterCommand::Owner(owner) => Ok(Self::resolved_owner(
                &OwnerSpecification::from_ast(owner, context)?,
            )),
            _ => todo!(),
        }
    }
}

#[cfg(test)]
mod test_analyze_alter_obj_change_owner {
    use crate::{
        sem::AlterObjSubCommand,
        test_helpers::{TestParseContext, alter_syntax, test_context},
    };

    use testresult::TestResult;

    #[rstest::rstest]
    fn test_analyze_alter_obj_change_owner(mut test_context: TestParseContext) -> TestResult {
        let command = alter_syntax::owner()?;
        let _result = AlterObjSubCommand::from_ast_owner(&command, &mut test_context)?;
        Ok(())
    }
}

impl AlterObjSubCommand {
    pub(crate) fn check_ast_missing_column(
        context: &mut impl ParseContext,
        table: &TableName,
        column: &ColumnName,
    ) -> Result<bool, AnalysisError> {
        if let Some(definition) = context.get_table(table)
            && !definition.has_column(column)
        {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                table, column,
            ))?;
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod test_analyze_sqlite_alter_table_reports_drop_missing_column {
    #[cfg(feature = "sqlite")]
    use crate::{
        sem::{RelationAlteration, SourcePathWithSpan},
        test_helpers::{
            alter_table::{make_column, parse_sqlite_alter_table, sqlite_context},
            source_span,
        },
    };

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    fn test_analyze_sqlite_alter_table_reports_drop_missing_column(
        source_span: SourcePathWithSpan,
    ) {
        let alter_table = parse_sqlite_alter_table("alter table users drop column missing");
        let mut context = sqlite_context();
        context.setup_table("users", &[make_column("name")], &source_span);

        let (_, context) =
            RelationAlteration::from_ast_and_apply_at(&alter_table, context, &source_span)
                .expect("sqlite alter table should analyze")
                .into_parts();
        assert_eq!(context.reported_problem_count(), 1);
    }
}

#[cfg(test)]
mod test_analyze_sqlite_alter_table_reports_existing_column {
    #[cfg(feature = "sqlite")]
    use crate::{
        sem::{RelationAlteration, SourcePathWithSpan},
        test_helpers::{
            alter_table::{make_column, parse_sqlite_alter_table, sqlite_context},
            source_span,
        },
    };

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    fn test_analyze_sqlite_alter_table_reports_existing_column(source_span: SourcePathWithSpan) {
        let alter_table = parse_sqlite_alter_table("alter table users add column name text");
        let mut context = sqlite_context();
        context.setup_table("users", &[make_column("name")], &source_span);

        let (_, context) =
            RelationAlteration::from_ast_and_apply_at(&alter_table, context, &source_span)
                .expect("sqlite alter table should analyze")
                .into_parts();
        assert_eq!(context.reported_problem_count(), 1);
    }
}

impl AlterObjSubCommand {
    pub(crate) fn from_ast(
        ast: &AstAlterCommand,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        match ast {
            AstAlterCommand::Postgres(command) => Self::from_ast_postgres(command, context, table),
            AstAlterCommand::Owner(_) => Self::from_ast_owner(ast, context),
            AstAlterCommand::Default(name, expr) => {
                Self::from_ast_default(context, table, name, Some(expr))
            }
            AstAlterCommand::Constraint(constraint) => {
                Self::from_ast_constraint(context, table, constraint)
            }
            AstAlterCommand::Cluster(name) => Self::from_ast_cluster(context, table, name),
            AstAlterCommand::Rename(name) => Self::from_ast_rename(context, name),
            AstAlterCommand::AddColumn(column) => Self::from_ast_add_column(context, table, column),
            AstAlterCommand::AlterColumn(name, column)
                if context.dialect() == AstDialect::sqlite() =>
            {
                Self::from_ast_alter_column(context, table, name, column)
            }
            AstAlterCommand::RenameColumn(from, to) => {
                Self::from_ast_rename_column(context, table, from, to)
            }
            AstAlterCommand::DropColumn(name) if context.dialect() == AstDialect::sqlite() => {
                Self::from_ast_drop_column(context, table, name)
            }
            _ => todo!(),
        }
    }

    pub(crate) fn from_ast_default(
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
        expr: Option<&AstExpr>,
    ) -> Result<Self, AnalysisError> {
        let name = ColumnName::from(name);
        let Some(definition) = context.get_table(table) else {
            return Ok(Self::rejected_default_target(&name));
        };
        let Some(column) = definition.get_column_def(&name) else {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                table, &name,
            ))?;
            return Ok(Self::rejected_default_target(&name));
        };
        let column = column.clone();
        Self::default_for_column(context, table, name, &column, expr)
    }

    pub(crate) fn apply_default_to(
        self,
        column: &mut ColumnDefinition,
    ) -> Option<Option<Box<DefaultColumnConstraint>>> {
        let default = match self {
            Self::SetTableColumnDefault(value) => Some(value),
            Self::DropColumnDefault(_) => None,
            _ => return None,
        };
        column.replace_default(default.as_deref().cloned());
        Some(default)
    }

    pub(crate) fn default_for_column(
        context: &mut impl ParseContext,
        table: &TableName,
        name: ColumnName,
        column: &ColumnDefinition,
        expr: Option<&AstExpr>,
    ) -> Result<Self, AnalysisError> {
        if let Some(problem) = column.default_target_problem() {
            context
                .report_analysis_problem(AnalysisProblem::alter_column(table, &name, &problem))?;
            return Ok(Self::rejected_default_target(&name));
        }
        let Some(expr) = expr else {
            return Ok(Self::drop_column_default(&name));
        };
        let target = column.get_type().cloned();
        let default = DefaultColumnConstraint::from_ast_expression(context, table, &name, expr)?;
        let problem =
            ColumnDefinition::default_expression_problem(target.as_ref(), context, default.expr())?;
        let change = Self::SetTableColumnDefault(Box::new(default));
        if let Some(problem) = problem {
            context
                .report_analysis_problem(AnalysisProblem::alter_column(table, &name, &problem))?;
            return Ok(Self::Rejected(Box::new(change)));
        }
        Ok(change)
    }
}

#[cfg(test)]
mod test_analyze_alter_obj_column_default {
    use crate::{
        names::{ColumnName, FullName, TableName},
        sem::{
            ColumnConstraintTrait, ColumnDefinition, PgBuiltInType, ScalarConstExpr, SemScalarExpr,
            SourcePathWithSpan, alter_table::AlterObjSubCommand,
        },
        test_helpers::{TestParseContext, alter_syntax, source_span, test_context},
    };

    use testresult::TestResult;

    #[rstest::rstest]
    fn test_analyze_alter_obj_column_default(
        mut test_context: TestParseContext,
        source_span: SourcePathWithSpan,
    ) -> TestResult {
        // alter table ...
        //   alter column value set default(0)
        test_context.setup_table(
            "table1",
            &[ColumnDefinition::new(
                &Some(ColumnName::from("value")),
                Some(&PgBuiltInType::int4()),
                None,
                &[],
            )],
            &source_span,
        );

        let command = alter_syntax::default_command()?;
        let table_name = TableName::from(FullName::with_schema("public", "table1"));
        let (res, test_context) =
            AlterObjSubCommand::from_ast_and_report(&command, test_context, &table_name)?;
        let AlterObjSubCommand::SetTableColumnDefault(default) = res else {
            panic!("unexpected response {res:#?}");
        };
        assert_eq!(default.column_name().as_str(), "value");
        let SemScalarExpr::Const(ScalarConstExpr::Integer(val)) = default.expr() else {
            panic!("unexpected default {default:#?}");
        };
        assert_eq!(*val, 0);
        assert_eq!(test_context.reported_problem_count(), 0);

        Ok(())
    }
}

impl AlterObjSubCommand {
    pub(crate) fn from_ast_constraint(
        context: &mut impl ParseContext,
        table: &TableName,
        constraint: &AstTableConstraint,
    ) -> Result<Self, AnalysisError> {
        // Constraint-created indexes need the matched key even when the stored
        // table declaration remains unqualified.
        let resolved_table = context.resolve_table_name(table);
        let table = resolved_table.as_ref().unwrap_or(table);
        Ok(Self::add_constraint(&Constraint::from_ast_table(
            constraint, context, table,
        )?))
    }

    pub(crate) fn from_ast_cluster(
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
    ) -> Result<Self, AnalysisError> {
        let Some(resolved_table) = context.resolve_table_name(table) else {
            // The enclosing ALTER TABLE resolver already reports the absent table.
            return Ok(Self::cluster_on(name));
        };
        let index_name = FullName::new(
            &resolved_table.full_name().catalog().cloned(),
            &resolved_table.full_name().schema().cloned(),
            &LocalName::from(name),
        );
        let command = Self::cluster_on(name);
        let problem = match context.get_index_impl(&index_name) {
            None => AnalysisProblem::index_not_found(name),
            Some(index) if !index.belongs_to(context, &resolved_table) => AnalysisProblem::index(
                &IndexProblem::target(&index_name, IndexProblemKind::ClusterOnWrongTable),
            ),
            Some(_) => return Ok(command),
        };
        context.report_analysis_problem(problem)?;
        Ok(Self::Rejected(Box::new(command)))
    }

    pub(crate) fn from_ast_rename(
        context: &mut impl ParseContext,
        name: &AstName,
    ) -> Result<Self, AnalysisError> {
        let name = TableName::from(FullName::from_ast_name(name)?);
        if context.get_table(&name).is_some() {
            context.report_analysis_problem(AnalysisProblem::relation_already_exists(&name))?;
        }
        Ok(Self::rename_to(&name))
    }

    pub(crate) fn from_ast_add_column(
        context: &mut impl ParseContext,
        table: &TableName,
        column: &AstColumn,
    ) -> Result<Self, AnalysisError> {
        Ok(Self::add_column(&ColumnAddition::analyze_single(
            context, table, column,
        )?))
    }

    pub(crate) fn from_ast_alter_column(
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
        column: &AstColumn,
    ) -> Result<Self, AnalysisError> {
        let name = ColumnName::from(name);
        let target_exists = Self::check_ast_missing_column(context, table, &name)?;
        let command =
            Self::alter_column(&name, &ColumnDefinition::from_ast(column, context, table)?);
        if !target_exists {
            return Ok(Self::Rejected(Box::new(command)));
        }
        Ok(command)
    }

    pub(crate) fn from_ast_rename_column(
        context: &mut impl ParseContext,
        table: &TableName,
        from: &str,
        to: &str,
    ) -> Result<Self, AnalysisError> {
        let (_, rename) = ColumnRename::resolve(
            context,
            table,
            &ColumnName::from(from),
            &ColumnName::from(to),
            false,
        )?;
        Ok(Self::analyzed_column_rename(&rename))
    }

    pub(crate) fn from_ast_drop_column(
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
    ) -> Result<Self, AnalysisError> {
        let name = ColumnName::from(name);
        let target = context.resolve_table_name(table);
        let table = target.as_ref().unwrap_or(table);
        let definition = if let Some(name) = &target {
            context.get_table_impl(name.full_name()).cloned()
        } else {
            None
        };
        let mut change = ColumnDrop::resolve(
            context,
            table,
            definition.as_ref(),
            &name,
            false,
            false,
            false,
        )?;
        change.finish(context, &[])?;
        Ok(Self::drop_column(&change))
    }

    pub(crate) fn from_ast_postgres_owner(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        if let Some(legacy) = &ast.legacy() {
            Self::from_ast_owner(legacy, context)
        } else {
            todo!()
        }
    }

    pub(crate) fn from_ast_postgres(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        match ast.operation() {
            AstAlterOperation::AttachPartition
            | AstAlterOperation::DetachPartition
            | AstAlterOperation::DetachPartitionFinalize
            | AstAlterOperation::AddInherit
            | AstAlterOperation::DropInherit
            | AstAlterOperation::AddOf
            | AstAlterOperation::DropOf => {
                let target = match context.resolve_relation_name(table.full_name()) {
                    Some(key) => context.get_table_impl(&key).cloned(),
                    None => None,
                };
                let (command, failure) = CreateTable::association(target.as_ref(), ast, context)?;
                if let Some(message) = failure {
                    context.report_analysis_problem(AnalysisProblem::query_analysis(
                        sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                        &message,
                    ))?;
                }
                return Ok(command);
            }
            AstAlterOperation::DropCluster => return Ok(Self::DropCluster),
            AstAlterOperation::DropOids => return Ok(Self::DropOids),
            AstAlterOperation::SetLogged => return Ok(Self::SetUnlogged(false)),
            AstAlterOperation::SetUnlogged => return Ok(Self::SetUnlogged(true)),
            AstAlterOperation::SetTablespace => return Ok(Self::SetTablespace(ast.name().clone())),
            AstAlterOperation::SetAccessMethod => return Self::table_method(ast.name(), context),
            AstAlterOperation::SetRelOptions => return Self::storage_parameters(ast, false),
            AstAlterOperation::ResetRelOptions => return Self::storage_parameters(ast, true),
            _ => (),
        }
        if matches!(ast.operation(), AstAlterOperation::ColumnDefault) {
            let expression = match ast.definition() {
                AstAlterDefinition::None => None,
                AstAlterDefinition::Expression(value) => Some(value),
                _ => return AnalysisError::raise_unexpected_input("column default"),
            };
            return Self::from_ast_default(context, table, ast.name().as_str(), expression);
        }
        if let Some(command) = AlterConstraint::from_ast_command(ast, context, table)? {
            return Ok(command);
        }
        if ColumnAttributeAction::phase_from_ast_operation(&ast.operation()).is_some() {
            return Self::from_ast_single_column_attribute(ast, context, table);
        }
        if let Some(legacy) = &ast.legacy() {
            Self::from_ast(legacy, context, table)
        } else {
            todo!()
        }
    }
}

impl AlterView {
    pub(crate) fn from_ordinary_actions(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Option<Self>, ResolutionFailure> {
        if !matches!(
            ast.kind(),
            AstAlterRelationKind::View | AstAlterRelationKind::Table
        ) {
            return Ok(None);
        }
        let requested = FullName::from_ast_name(ast.name())?;
        let Some(name) = expand_relation_search_path(context, &requested, |key| {
            context
                .get_view_impl(key)
                .filter(|view| !view.is_materialized())
                .map(|_| key.clone())
        }) else {
            return Ok(None);
        };
        let view = context
            .get_view_impl(&name)
            .expect("resolved ordinary view");
        let id = view.id();
        let definition = view
            .ordinary_definition()
            .expect("ordinary definition")
            .clone();
        let mut actions = Vec::new();
        for (position, command) in ast.commands().iter().enumerate() {
            let result = AlterObjSubCommand::from_ast_view_action(command, context);
            let valid = match ResolutionFailure::finish(result, context)? {
                Some(Some(action)) => {
                    let valid = action.validate_for_view(context, &definition)?;
                    actions.push(action);
                    valid
                }
                Some(None)
                    if matches!(ast.kind(), AstAlterRelationKind::Table) && actions.is_empty() =>
                {
                    return Ok(None);
                }
                Some(None) => {
                    context.report_analysis_problem(AnalysisProblem::view(
                        &ViewProblem::invalid_alter(),
                    ))?;
                    false
                }
                None => false,
            };
            if !valid {
                let change = Self::new(Some(id), None, &actions, source);
                return Ok(Some(
                    change.rejected(ast, ViewAlterRejection::InvalidAction(position)),
                ));
            }
        }
        let change = Self::new(Some(id), None, &actions, source);
        Ok(Some(change))
    }
}

impl AlterObjSubCommand {
    pub(crate) fn from_ast_view_action(
        ast: &AstAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, ResolutionFailure> {
        match ast {
            AstAlterCommand::Postgres(command) => {
                Self::from_ast_postgres_view_action(command, context)
            }
            AstAlterCommand::Owner(_) => Ok(Some(Self::from_ast_owner(ast, context)?)),
            AstAlterCommand::Default(name, expression) => {
                Self::from_ast_view_default(context, name, expression).map(Some)
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn from_ast_postgres_view_action(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, ResolutionFailure> {
        match ast.operation() {
            AstAlterOperation::Owner => Ok(Some(Self::from_ast_postgres_owner(ast, context)?)),
            AstAlterOperation::ColumnDefault => {
                Self::from_ast_postgres_view_column_default(ast, context)
            }
            AstAlterOperation::SetRelOptions | AstAlterOperation::ResetRelOptions => {
                Ok(Some(Self::storage_parameters(
                    ast,
                    matches!(ast.operation(), AstAlterOperation::ResetRelOptions),
                )?))
            }
            AstAlterOperation::EnableTrigger
            | AstAlterOperation::EnableAlwaysTrigger
            | AstAlterOperation::EnableTriggerAll
            | AstAlterOperation::EnableTriggerUser
            | AstAlterOperation::DisableTrigger
            | AstAlterOperation::EnableReplicaTrigger
            | AstAlterOperation::DisableTriggerAll
            | AstAlterOperation::DisableTriggerUser
            | AstAlterOperation::EnableRule
            | AstAlterOperation::EnableAlwaysRule
            | AstAlterOperation::DisableRule
            | AstAlterOperation::EnableReplicaRule => {
                Err(ResolutionFailure::view(&ViewProblem::invalid_alter()))
            }
            _ => Ok(None),
        }
    }

    fn from_ast_postgres_view_column_default(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, ResolutionFailure> {
        let value = SemScalarExpr::from_ast_view_default_definition(ast.definition(), context)?;
        let column = ColumnName::from(ast.name().as_str());
        let action = match value {
            Some(value) => Self::column_default(&column, &value),
            None => Self::drop_column_default(&column),
        };
        Ok(Some(action))
    }
}

impl AlterObjSubCommand {
    fn from_ast_view_default(
        context: &mut impl ParseContext,
        name: &str,
        expression: &AstExpr,
    ) -> Result<Self, ResolutionFailure> {
        let value = SemScalarExpr::from_ast(
            expression,
            context,
            &ScalarAnalysisContext::new(&WithClause::default(), &FromClause::default()),
        )?;
        Ok(Self::column_default(&ColumnName::from(name), &value))
    }
}

impl AlterTable {
    pub(crate) const fn is_ast_table_rename(ast: &AstAlterCommand) -> bool {
        matches!(
            ast,
            AstAlterCommand::Rename(_) | AstAlterCommand::SetSchema(_)
        )
    }

    pub(crate) fn rename_destination_from_ast(
        ast: &AstAlterCommand,
        original: &FullName,
    ) -> Result<TableName, AnalysisError> {
        if let AstAlterCommand::SetSchema(name) = ast {
            let target = FullName::from_ast_name(name)?;
            let schema = SchemaName::from(target.name().as_str());
            return Ok(TableName::from(original.replace_schema(&schema)));
        }
        let AstAlterCommand::Rename(name) = ast else {
            return AnalysisError::raise_unexpected_input("table rename command");
        };
        let local = FullName::from_ast_name(name)?;
        Ok(TableName::from(FullName::new(
            &original.catalog().cloned(),
            &original.schema().cloned(),
            local.name(),
        )))
    }
}

impl AlterObjSubCommand {
    pub(crate) fn from_ast_column_attribute(
        ast: &AstAlterCommand,
        context: &mut impl ParseContext,
        table: &TableName,
        staged: &mut Option<CreateTable>,
        if_exists: bool,
    ) -> Result<Self, AnalysisError> {
        let AstAlterCommand::Postgres(command) = ast else {
            unreachable!("checked attribute command");
        };
        Self::from_ast_postgres_column_attribute(command, context, table, staged, if_exists)
    }
}

impl AlterObjSubCommand {
    pub(crate) fn from_ast_single_column_attribute(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        let resolved = context.resolve_table_name(table);
        let table = resolved.as_ref().unwrap_or(table);
        let mut staged = if let Some(name) = &resolved {
            context.get_table_impl(name.full_name()).cloned()
        } else {
            None
        };
        Self::from_ast_postgres_column_attribute(ast, context, table, &mut staged, false)
    }

    pub(crate) fn from_ast_postgres_column_attribute(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        table: &TableName,
        staged: &mut Option<CreateTable>,
        if_exists: bool,
    ) -> Result<Self, AnalysisError> {
        let column = ColumnName::from(ast.name().as_str());
        let definition = if let Some(table) = staged.as_ref() {
            table.get_column_def(&column)
        } else {
            None
        };
        let change = AlterColumnAttributes::analyze_column(
            ast,
            staged.as_ref(),
            definition,
            &column,
            context,
            if_exists,
        )?;
        for problem in change.problems() {
            context
                .report_analysis_problem(AnalysisProblem::alter_column(table, &column, problem))?;
        }
        if let Some(staged) = staged {
            change.apply(staged);
        }
        Ok(Self::column_attributes(&change))
    }
}

#[cfg(test)]
mod test_standalone_semantic_command_api_resolves_column_attributes {
    use crate::{
        sem::AlterObjSubCommand,
        test_helpers::{alter_syntax, column_attributes as test_helpers},
    };

    #[test]
    fn standalone_semantic_command_api_resolves_column_attributes() -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
        let syntax = alter_syntax::command("ALTER TABLE t ALTER a SET STATISTICS 42")?;
        let (command, context) =
            AlterObjSubCommand::from_ast_and_report(&syntax, context, &test_helpers::table_name())?;
        let change = command.column_attribute_change().unwrap();
        assert!(change.can_apply());
        assert_eq!(
            change.action().statistics_target().unwrap().effective(),
            Some(42)
        );
        assert!(change.binding().definition().is_some());
        assert!(context.problems().is_empty());
        // Command analysis returns semantics without applying the enclosing DDL.
        assert_eq!(
            test_helpers::column(&context, "a").statistics_target(),
            None
        );
        Ok(())
    }
}

impl AlterObjSubCommand {
    pub(crate) fn materialized_action(
        command: &AstAlterCommand,
        context: &mut impl ParseContext,
        name: &FullName,
        view: &ViewLike,
    ) -> Result<Option<Self>, AnalysisError> {
        let AstAlterCommand::Postgres(ast) = command else {
            return match command {
                AstAlterCommand::Owner(_) => Self::from_ast_owner(command, context).map(Some),
                AstAlterCommand::ExtensionDependency(extension, remove)
                    if context.extension_exists(extension) =>
                {
                    Ok(Some(if *remove {
                        Self::NoDependsOnExtension(extension.clone())
                    } else {
                        Self::DependsOnExtension(extension.clone())
                    }))
                }
                _ => Ok(None),
            };
        };
        let operation = ast.operation();
        let action = match operation {
            AstAlterOperation::Owner => Self::from_ast_owner(command, context)?,
            AstAlterOperation::Cluster => {
                let index = FullName::new(
                    &None,
                    &name.schema().cloned(),
                    &LocalName::from(ast.name().as_str()),
                );
                if context
                    .get_index_impl(&index)
                    .is_none_or(|index| index.target().view_id() != Some(view.id()))
                {
                    return Ok(None);
                }
                Self::cluster_on(ast.name())
            }
            AstAlterOperation::DropCluster
            | AstAlterOperation::SetTablespace
            | AstAlterOperation::SetAccessMethod
            | AstAlterOperation::SetRelOptions
            | AstAlterOperation::ResetRelOptions => {
                Self::from_ast_postgres(ast, context, &TableName::from(name.clone()))?
            }
            AstAlterOperation::SetStorage
            | AstAlterOperation::SetCompression
            | AstAlterOperation::SetStatistics
            | AstAlterOperation::SetOptions
            | AstAlterOperation::ResetOptions => {
                let column = ColumnName::from(ast.name().as_str());
                let Some(binding) = view.get_column_def(&column) else {
                    return Ok(None);
                };
                return Self::column_setting(ast, context, name, &binding);
            }
            _ => return Ok(None),
        };
        if matches!(action, Self::SetAccessMethod(Err(_)))
            || matches!(&action, Self::ChangeOwner(owner) if !owner.can_apply())
        {
            return Ok(None);
        }
        Ok(Some(action))
    }
}

impl AlterObjSubCommand {
    pub(crate) fn column_setting(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        name: &FullName,
        binding: &ColumnDefinition,
    ) -> Result<Option<Self>, AnalysisError> {
        ast.operation().column_setting(ast, context, name, binding)
    }
    fn storage_setting(
        column: ColumnName,
        value: &str,
        context: &impl ParseContext,
    ) -> Option<Self> {
        if value.eq_ignore_ascii_case("default")
            && context.postgres_version().is_some_and(|v| v.major() < 16)
        {
            return None;
        }
        Some(Self::ColumnStorage(column, value.to_owned()))
    }
    fn compression_setting(column: ColumnName, value: &str) -> Self {
        Self::ColumnCompression(column, value.to_owned())
    }
    fn attribute_setting(
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        name: &FullName,
        column: ColumnName,
        binding: &ColumnDefinition,
    ) -> Result<Option<Self>, AnalysisError> {
        let operation = ast.operation();
        let action =
            ColumnAttributeAction::from_ast_operation(&operation, ast.definition(), false)?;
        let mut problems = action.validate_options();
        if ColumnAttributeAction::ast_operation_sets_statistics(&operation) {
            ColumnAttributeAction::validate_ast_statistics(
                ast.definition(),
                context,
                &mut problems,
            )?;
        }
        for problem in &problems {
            context.report_analysis_problem(AnalysisProblem::alter_column(
                &TableName::from(name.clone()),
                &column,
                problem,
            ))?;
        }
        let change = AlterColumnAttributes::new(
            &column,
            &ColumnAttributeBinding::resolved(binding),
            &action,
            &problems,
        );
        if !change.can_apply() {
            return Ok(None);
        }
        Ok(Some(Self::column_attributes(&change)))
    }
}
trait ColumnSettingOperation {
    fn column_setting(
        self,
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        name: &FullName,
        binding: &ColumnDefinition,
    ) -> Result<Option<AlterObjSubCommand>, AnalysisError>;
}
impl ColumnSettingOperation for AstAlterOperation {
    fn column_setting(
        self,
        ast: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
        name: &FullName,
        binding: &ColumnDefinition,
    ) -> Result<Option<AlterObjSubCommand>, AnalysisError> {
        let column = ColumnName::from(ast.name().as_str());
        match (self, ast.definition()) {
            (Self::SetStorage, AstAlterDefinition::Text(value)) => {
                Ok(AlterObjSubCommand::storage_setting(column, value, context))
            }
            (Self::SetCompression, AstAlterDefinition::Text(value)) => {
                Ok(Some(AlterObjSubCommand::compression_setting(column, value)))
            }
            _ => AlterObjSubCommand::attribute_setting(ast, context, name, column, binding),
        }
    }
}
