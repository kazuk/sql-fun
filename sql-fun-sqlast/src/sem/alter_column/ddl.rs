//! Analysis owned by the semantic definitions in this module.

use crate::sem::{ForeignAction, ForeignAlterProblem, create_foreign_table::ActionResult};
use crate::{
    ast::{
        AlterCommand as AstAlterCommand, Expr as AstExpr, Literal as AstLiteral,
        SyntaxOption as AstSyntaxOption, SyntaxValue as AstSyntaxValue,
        ddl::{
            AlterDefinition as AstAlterDefinition, AlterOperation as AstAlterOperation,
            PostgresAlterCommand as AstPostgresAlterCommand,
        },
    },
    context::ParseContext,
    names::{ColumnName, FullName},
    sem::{
        AlterColumnAttributes, AnalysisError, ColumnAttributeAction, ColumnAttributeBinding,
        ColumnAttributeOption, ColumnDefinition, CreateTable, problem::AlterColumnProblem,
    },
};
use crate::{
    names::TableName,
    sem::{AlterObjSubCommand, ColumnCollection},
};

impl ColumnAttributeAction {
    pub(crate) fn phase_from_ast_command(ast: &AstAlterCommand) -> Option<u8> {
        if let AstAlterCommand::Postgres(command) = ast {
            Self::phase_from_ast_operation(&command.operation())
        } else {
            None
        }
    }
}

impl ColumnAttributeAction {
    pub(crate) const fn ast_operation_drops_not_null(ast: &AstAlterOperation) -> bool {
        matches!(ast, AstAlterOperation::DropNotNull)
    }

    pub(crate) const fn ast_operation_drops_expression(ast: &AstAlterOperation) -> bool {
        matches!(ast, AstAlterOperation::DropExpression)
    }

    pub(crate) const fn ast_operation_sets_statistics(ast: &AstAlterOperation) -> bool {
        matches!(ast, AstAlterOperation::SetStatistics)
    }

    pub(crate) fn from_ast_operation(
        ast: &AstAlterOperation,
        definition: &AstAlterDefinition,
        missing_ok: bool,
    ) -> Result<Self, AnalysisError> {
        match ast {
            AstAlterOperation::SetNotNull => Ok(Self::not_null(true)),
            AstAlterOperation::DropNotNull => Ok(Self::not_null(false)),
            AstAlterOperation::DropExpression => Ok(Self::drop_expression(missing_ok)),
            AstAlterOperation::SetStatistics => Ok(Self::statistics(
                Self::statistics_from_ast_definition(definition)?,
            )),
            AstAlterOperation::SetOptions => Ok(Self::options(
                &ColumnAttributeOption::from_ast_definition_list(definition)?,
                false,
            )),
            AstAlterOperation::ResetOptions => Ok(Self::options(
                &ColumnAttributeOption::from_ast_definition_list(definition)?,
                true,
            )),
            _ => unreachable!("checked attribute operation"),
        }
    }

    pub(crate) const fn phase_from_ast_operation(ast: &AstAlterOperation) -> Option<u8> {
        match ast {
            AstAlterOperation::DropNotNull | AstAlterOperation::DropExpression => Some(0),
            AstAlterOperation::SetNotNull => Some(1),
            AstAlterOperation::SetStatistics
            | AstAlterOperation::SetOptions
            | AstAlterOperation::ResetOptions => Some(2),
            _ => None,
        }
    }
}

impl ColumnAttributeAction {
    pub(crate) fn statistics_from_ast_definition(
        ast: &AstAlterDefinition,
    ) -> Result<Option<i32>, AnalysisError> {
        match ast {
            AstAlterDefinition::None => Ok(None),
            AstAlterDefinition::Expression(expr) => {
                Self::statistics_integer_from_ast_expression(expr)
                    .map(Some)
                    .ok_or_else(|| AnalysisError::unexpected_input_error("statistics integer"))
            }
            _ => AnalysisError::raise_unexpected_input("statistics definition"),
        }
    }
}

impl ColumnAttributeOption {
    pub(crate) fn from_ast_definition_list(
        ast: &AstAlterDefinition,
    ) -> Result<Vec<Self>, AnalysisError> {
        if let AstAlterDefinition::Options(options) = ast {
            options.iter().map(Self::from_ast).collect()
        } else {
            AnalysisError::raise_unexpected_input("column attribute options")
        }
    }
}

impl ColumnAttributeAction {
    pub(crate) fn validate_ast_statistics(
        ast: &AstAlterDefinition,
        context: &impl ParseContext,
        problems: &mut Vec<AlterColumnProblem>,
    ) -> Result<(), AnalysisError> {
        match Self::statistics_from_ast_definition(ast)? {
            Some(value) if value < -1 => {
                problems.push(AlterColumnProblem::statistics_too_low(value))
            }
            Some(value) if value > 10000 => {
                problems.push(AlterColumnProblem::statistics_reduced(value))
            }
            None => {
                let configured = context.get_args().postgres_version(context.metadata())?;
                let Ok(version) = configured
                    .to_string()
                    .parse::<::sql_fun_core::PostgresVersion>()
                else {
                    todo!("custom PostgreSQL version capabilities");
                };
                if version.major() < 17 {
                    problems.push(AlterColumnProblem::version());
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub(crate) const fn statistics_integer_from_ast_expression(ast: &AstExpr) -> Option<i32> {
        if let AstExpr::Literal(value) = ast {
            Self::statistics_integer_from_ast_literal(value)
        } else {
            None
        }
    }
}

impl ColumnAttributeOption {
    pub(crate) fn value_from_ast_expression(ast: &AstExpr) -> Result<String, AnalysisError> {
        if let AstExpr::Literal(value) = ast {
            Self::value_from_ast_literal(value)
        } else {
            AnalysisError::raise_unexpected_input("column option constant")
        }
    }
}

impl ColumnAttributeAction {
    pub(crate) const fn statistics_integer_from_ast_literal(ast: &AstLiteral) -> Option<i32> {
        if let AstLiteral::Integer(value) = ast {
            Some(*value)
        } else {
            None
        }
    }
}

impl ColumnAttributeOption {
    pub(crate) fn value_from_ast_literal(ast: &AstLiteral) -> Result<String, AnalysisError> {
        match ast {
            AstLiteral::Integer(value) => Ok(value.to_string()),
            AstLiteral::String(value) | AstLiteral::Numeric(value) | AstLiteral::Keyword(value) => {
                Ok(value.clone())
            }
            AstLiteral::Boolean(value) => Ok(value.to_string()),
            _ => AnalysisError::raise_unexpected_input("column option literal"),
        }
    }

    pub(crate) fn from_ast(ast: &AstSyntaxOption) -> Result<Self, AnalysisError> {
        let name = if let Some(namespace) = &ast.namespace() {
            format!("{namespace}.{}", ast.name())
        } else {
            ast.name().clone()
        };
        let value = ast.value().as_ref().map(Self::value_from_ast).transpose()?;
        Ok(Self::new(&name, value.as_deref()))
    }

    pub(crate) fn value_from_ast(ast: &AstSyntaxValue) -> Result<String, AnalysisError> {
        match ast {
            AstSyntaxValue::Expression(value) => Self::value_from_ast_expression(value),
            AstSyntaxValue::Type(value) => Ok(FullName::from_ast_name(value.name())?.to_string()),
        }
    }
}

impl ColumnAttributeAction {
    fn bind_definition(
        &self,
        ast: &AstPostgresAlterCommand,
        table: Option<&CreateTable>,
        definition: &ColumnDefinition,
        column: &ColumnName,
        context: &mut impl ParseContext,
        problems: &mut Vec<AlterColumnProblem>,
    ) -> Result<ColumnAttributeBinding, AnalysisError> {
        if Self::ast_operation_drops_not_null(&ast.operation()) {
            if definition.has_inline_primary_key()
                || table.is_some_and(|t| t.primary_key_columns().contains(&column))
            {
                problems.push(AlterColumnProblem::primary_key());
            }
            if definition.has_identity() {
                problems.push(AlterColumnProblem::identity());
            }
            if table.is_some_and(|t| t.replica_identity().requires_not_null(column, context)) {
                problems.push(AlterColumnProblem::replica_identity());
            }
        }
        if Self::ast_operation_drops_expression(&ast.operation()) {
            if definition.has_virtual_generation() {
                problems.push(AlterColumnProblem::virtual_generated());
            } else if !definition.has_stored_generation() && !ast.missing_ok() {
                problems.push(AlterColumnProblem::not_stored_generated());
            }
        }
        if Self::ast_operation_sets_statistics(&ast.operation()) {
            if definition.has_virtual_generation() {
                problems.push(AlterColumnProblem::virtual_generated());
            }
            Self::validate_ast_statistics(ast.definition(), context, problems)?;
        }

        problems.extend(self.validate_options());
        Ok(ColumnAttributeBinding::resolved(definition))
    }
}

impl AlterColumnAttributes {
    pub(crate) fn stage_foreign(
        columns: &mut ColumnCollection,
        relation: &FullName,
        name: ColumnName,
        c: &AstPostgresAlterCommand,
        context: &mut impl ParseContext,
    ) -> ActionResult {
        let Some(column) = columns.get_column_mut(&name) else {
            return Ok(Err(ForeignAlterProblem::missing_column(&name)));
        };
        let change = Self::analyze_column(c, None, Some(column), &name, context, false)?;
        let action = change.action();
        if !change.can_apply() {
            return Ok(Err(ForeignAlterProblem::attribute(&name)));
        }
        if change.skips_missing_expression() {
            return Ok(Ok(ForeignAction::skip(name)));
        }
        action.apply(&TableName::from(relation.clone()), column);
        if let Some(value) = action.not_null_value() {
            return Ok(Ok(ForeignAction::nullability(name, value)));
        }
        Ok(Ok(ForeignAction::setting(
            AlterObjSubCommand::column_attributes(&change),
        )))
    }
}
impl AlterColumnAttributes {
    pub(crate) fn analyze_column(
        ast: &AstPostgresAlterCommand,
        table: Option<&CreateTable>,
        definition: Option<&ColumnDefinition>,
        column: &ColumnName,
        context: &mut impl ParseContext,
        if_exists: bool,
    ) -> Result<Self, AnalysisError> {
        let action = ColumnAttributeAction::from_ast_operation(
            &ast.operation(),
            ast.definition(),
            ast.missing_ok(),
        )?;
        let mut problems = Vec::new();
        let binding = if let Some(definition) = definition {
            action.bind_definition(ast, table, definition, column, context, &mut problems)?
        } else if table.is_some() {
            problems.push(AlterColumnProblem::missing_column());
            ColumnAttributeBinding::missing_column()
        } else {
            if !if_exists {
                problems.push(AlterColumnProblem::missing_relation());
            }
            ColumnAttributeBinding::missing_relation()
        };
        Ok(Self::new(column, &binding, &action, &problems))
    }
}
