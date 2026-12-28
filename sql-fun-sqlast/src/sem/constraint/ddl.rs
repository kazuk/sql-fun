//! Analysis owned by the semantic definitions in this module.

use crate::{
    ast::{
        AlterCommand as AstAlterCommand, AlterDefinition as AstAlterDefinition,
        ColumnConstraint as AstColumnConstraint, ForeignKeyAction,
        ForeignReference as AstForeignReference, TableConstraint as AstTableConstraint,
    },
    catalog_objects::Table,
    context::ParseContext,
    names::{ColumnName, FullName, LocalName, SchemaName, TableName},
    sem::{
        AlterObjSubCommand, AnalysisError, AnalysisProblem, CheckConstraint, ColumnCollection,
        ColumnNullabilityConstraint, Constraint, CreateTable, ForeignKeyConstraint,
        ForeignKeyTarget, PrimaryKeyConstraint, TableDeclaration, UniqueConstraint,
    },
};

impl Constraint {
    pub(crate) fn added_ast_constraint(ast: &AstAlterCommand) -> Option<&AstTableConstraint> {
        let definition = match ast {
            AstAlterCommand::Constraint(definition) => definition,
            AstAlterCommand::Postgres(command) => {
                if let AstAlterDefinition::Constraint(definition) = command.definition() {
                    definition
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        Some(definition)
    }

    pub(crate) fn from_ast_not_null(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        target: &TableName,
        pending: Option<&ColumnCollection>,
    ) -> Result<Option<Self>, AnalysisError> {
        let AstColumnConstraint::Nullability(true, conflict, validity) = ast.constraint() else {
            return Ok(None);
        };
        let keys = Self::columns_from_ast(ast);
        let [column] = keys.as_slice() else {
            return AnalysisError::raise_unexpected_input("NOT NULL constraint column");
        };
        let applicable = if let Some(table) = pending {
            table.check_reference_columns(context, target, &keys)?
        } else {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(target))?;
            false
        };
        let mut value = ColumnNullabilityConstraint::new(
            target,
            column,
            true,
            conflict.clone(),
            validity.clone(),
        );
        value.retain_declaration(ast.name().as_deref(), ast.extras().no_inherit());
        Ok(Some(Self::NotNull(value, applicable)))
    }

    fn from_ast_added_not_null(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        target: &TableName,
        pending: Option<&Table>,
    ) -> Result<Option<Self>, AnalysisError> {
        let Some(Self::NotNull(value, mut applicable)) =
            Self::from_ast_not_null(ast, context, target, pending.map(Table::declared_columns))?
        else {
            return Ok(None);
        };
        if applicable && let Some(table) = pending {
            applicable = table.validate_added_not_null(context, target, &value)?;
        }
        Ok(Some(Self::NotNull(value, applicable)))
    }

    fn validate_temporal_key(
        context: &mut impl ParseContext,
        table: &ColumnCollection,
        keys: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        let [_, .., column] = keys else {
            context.report_analysis_problem(AnalysisProblem::TemporalKeyTooShort)?;
            return Ok(false);
        };
        let Some(definition) = table.get_column_def(column) else {
            return Ok(false);
        };
        let Some(ty) = definition.get_type() else {
            return Ok(false);
        };
        if ty.is_array() == Some(false)
            && let Some(name) = ty.effective_name(context)
            && name.schema().is_some_and(SchemaName::is_pg_catalog)
            && let Some(definition) = context.get_type_impl(name)
            && definition.is_builtin()
            && definition
                .intrinsic_category()
                .is_some_and(|category| category.code() == 'R')
        {
            return Ok(true);
        }
        context.report_analysis_problem(AnalysisProblem::TemporalPeriodType(column.into()))?;
        Ok(false)
    }

    pub(crate) fn from_ast_added_constraint(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        target: &TableName,
        pending: Option<&Table>,
    ) -> Result<(Self, bool), AnalysisError> {
        if let Some(name) = ast.name() {
            LocalName::from(name.as_str()).lint_identifier_length(context)?;
        }
        if let Some(value) = Self::from_exclusion(ast, context, target, pending)? {
            let valid = value.declaration_validation_passed();
            return Ok((value, valid));
        }
        if ast.is_check() {
            let check =
                CheckConstraint::from_ast_table_constraint(ast, context, target, pending, true)?;
            return Ok((Self::check(&check), check.can_apply()));
        }
        if let Some(constraint) = Self::from_ast_added_not_null(ast, context, target, pending)? {
            let applicable = constraint.declaration_validation_passed();
            return Ok((constraint, applicable));
        }
        if let Some(pending) = pending {
            if ast.constraint().is_unique_key() {
                let keys = Self::columns_from_ast(ast);
                let mut valid = pending.check_reference_columns(context, target, &keys)?;
                let mut result = Self::from_ast_column_table(
                    ast.constraint(),
                    context,
                    target,
                    ast.name().as_deref().unwrap_or_default(),
                    &keys,
                )?;
                result.retain_key_deferrability(ast.extras().deferrable());
                result.retain_key_tablespace(ast.extras().tablespace().as_deref());
                if ast.extras().without_overlaps() {
                    valid &=
                        Self::validate_temporal_key(context, pending.declared_columns(), &keys)?;
                    result.mark_temporal_key(valid);
                }
                result.bind_index(pending.declared_columns(), context);
                return Ok((result, valid));
            }
            if let Some(mut constraint) = pending.declared_foreign_key(ast, context)? {
                constraint.validate_added_column_types(context, pending)?;
                let valid = constraint.declaration_validation_passed();
                return Ok((constraint, valid));
            }
        }
        let result = Self::from_ast_table(ast, context, target)?;
        let valid = result.declaration_validation_passed();
        Ok((result, valid))
    }

    pub(crate) fn ast_inline_key_is_deferrable(
        key: &AstTableConstraint,
        following: &[AstTableConstraint],
    ) -> bool {
        Self::inline_key_timing(key, following).0
    }

    pub(crate) fn inline_key_timing(
        key: &AstTableConstraint,
        following: &[AstTableConstraint],
    ) -> (bool, bool) {
        let mut deferrable = None;
        let mut deferred = key.extras().initially_deferred();
        for attribute in following {
            match attribute.constraint() {
                AstColumnConstraint::Deferrability(value) => deferrable = Some(*value),
                AstColumnConstraint::Deferred => deferred = true,
                AstColumnConstraint::Immediate => deferred = false,
                _ => break,
            }
        }
        (
            deferrable.unwrap_or(key.extras().deferrable() || deferred),
            deferred,
        )
    }

    pub(crate) fn from_ast_declared_key(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        table: &CreateTable,
    ) -> Result<Option<Self>, AnalysisError> {
        if !ast.constraint().is_unique_key() {
            return Ok(None);
        }

        let keys = Self::columns_from_ast(ast);
        let valid = table.check_reference_columns(context, table.name(), &keys)?;
        let mut constraint = Self::from_ast_column_table(
            ast.constraint(),
            context,
            table.name(),
            ast.name().as_deref().unwrap_or_default(),
            &keys,
        )?;
        constraint.retain_key_deferrability(ast.extras().deferrable());
        constraint.retain_key_tablespace(ast.extras().tablespace().as_deref());
        if ast.extras().without_overlaps() {
            let valid =
                Self::validate_temporal_key(context, table.declared_columns(), &keys)? && valid;
            constraint.mark_temporal_key(valid);
        }
        constraint.bind_index(table.declared_columns(), context);
        Ok(Some(constraint))
    }

    pub(crate) fn from_ast_table(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        if let Some(name) = ast.name() {
            LocalName::from(name.as_str()).lint_identifier_length(context)?;
        }
        if matches!(ast.constraint(), AstColumnConstraint::Exclusion) {
            let definition = context.get_table(table).cloned();
            if let Some(value) = Self::from_exclusion(ast, context, table, definition.as_ref())? {
                return Ok(value);
            }
        }
        if ast.is_check() {
            let definition = context.get_table(table).cloned();
            return CheckConstraint::from_ast_table_constraint(
                ast,
                context,
                table,
                definition.as_ref(),
                true,
            )
            .map(Constraint::Check);
        }
        if matches!(
            ast.constraint(),
            AstColumnConstraint::Nullability(true, _, _)
        ) {
            let definition = context.get_table(table).cloned();
            if let Some(constraint) =
                Self::from_ast_added_not_null(ast, context, table, definition.as_ref())?
            {
                return Ok(constraint);
            }
        }
        let keys = Self::columns_from_ast(ast);
        if context.get_table(table).is_none() {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(table))?;
        }
        for key in &keys {
            AlterObjSubCommand::check_ast_missing_column(context, table, key)?;
        }

        let name = ast.name().as_deref().unwrap_or_default();
        let mut constraint =
            Self::from_ast_column_table(ast.constraint(), context, table, name, &keys)?;
        constraint.retain_key_deferrability(ast.extras().deferrable());
        constraint.retain_key_tablespace(ast.extras().tablespace().as_deref());
        if ast.extras().without_overlaps() {
            let definition = context.get_table(table).cloned();
            let valid = if let Some(definition) = &definition {
                Self::validate_temporal_key(context, definition.declared_columns(), &keys)?
                    && keys
                        .iter()
                        .all(|key| definition.get_column_def(key).is_some())
            } else {
                false
            };
            constraint.mark_temporal_key(valid);
        }
        if ast.constraint().is_unique_key()
            && let Some(definition) = context.get_table(table)
        {
            constraint.bind_index(definition.declared_columns(), context);
        }
        constraint.set_foreign_key_delete_columns(&Self::delete_columns_from_ast(ast));
        constraint.bind_ast_temporal_foreign_key(ast, context, None::<&Table>)?;
        Ok(constraint)
    }
}

#[cfg(test)]
mod test_analyze_alter_obj_add_constraint {
    use crate::{
        ast::CreateTableMode,
        names::{FullName, TableName},
        sem::{Constraint, CreateTable, SourcePathWithSpan},
        test_helpers,
        test_helpers::{TestParseContext, source_span, test_context},
    };
    use ::testresult::TestResult;

    #[rstest::rstest]
    fn test_analyze_alter_obj_add_constraint(
        mut test_context: TestParseContext,
        source_span: SourcePathWithSpan,
    ) -> TestResult {
        let constraint = test_helpers::synthetic_primary_constraint();
        let table_name = TableName::from(FullName::with_schema("public", "table1"));
        let create_table = CreateTable::new(
            &table_name,
            vec![],
            CreateTableMode::Default,
            false,
            &source_span,
        );
        test_context.set_get_table_impl_result(table_name.full_name(), &Some(create_table));
        let _result = Constraint::from_ast_table(&constraint, &mut test_context, &table_name)?;
        Ok(())
    }
}

#[cfg(test)]
mod test_analyze {
    use crate::{sem::Constraint, test_helpers};

    #[rstest::rstest]
    #[case::explicit("parent(id)")]
    fn direct_analysis_retains_the_matched_catalog_key(
        #[case] reference: &str,
    ) -> testresult::TestResult {
        let mut context = test_helpers::foreign_keys_apply(
            test_helpers::parents(),
            "CREATE TABLE a.child(id integer)",
        );
        let syntax = test_helpers::postgres_table_constraint(&format!(
            "ALTER TABLE a.child ADD FOREIGN KEY(id) REFERENCES {reference}"
        ));
        let result = Constraint::from_ast_table(
            &syntax,
            &mut context,
            &test_helpers::foreign_keys_name("a", "child"),
        )?;
        let result = result.as_foreign_key().unwrap();
        assert_eq!(
            result.target_table(&context),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert_eq!(
            result.target_columns(),
            Some(&[crate::names::ColumnName::from("id")][..])
        );
        test_helpers::reversed_path(&mut context);
        assert_eq!(
            result.target_table(&context),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert!(context.problems().is_empty());
        Ok(())
    }
    #[test]
    fn common_ast_expands_omitted_columns_from_the_bound_parent() {
        use crate::context::TableInfoRead;
        let context = test_helpers::bind(test_helpers::parents(), "child", "parent", true);
        let table = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        let constraint = table.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(
            constraint.target_columns(),
            Some(&[crate::names::ColumnName::from("id")][..])
        );
        assert_eq!(
            constraint.target_table(&context),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert!(context.problems().is_empty());
    }
}

impl Constraint {
    pub(crate) fn from_ast_column_table(
        ast: &AstColumnConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
        keys: &[ColumnName],
    ) -> Result<Self, AnalysisError> {
        match ast {
            AstColumnConstraint::PrimaryKey(_, _) => Ok(Self::ast_table_primary_key(name, keys)),
            AstColumnConstraint::Unique(_) => Ok(Self::ast_table_unique(name, keys)),
            AstColumnConstraint::ForeignKey(reference) => {
                Self::from_ast_foreign_reference(reference, context, table, name, keys)
            }
            _ => todo!(),
        }
    }

    pub(crate) fn ast_table_primary_key(name: &str, keys: &[ColumnName]) -> Self {
        Self::primary_key(&PrimaryKeyConstraint::new(name, keys))
    }

    pub(crate) fn ast_table_unique(name: &str, keys: &[ColumnName]) -> Self {
        Self::unique(&UniqueConstraint::new(name, keys))
    }

    pub(crate) fn from_ast_foreign_reference(
        ast: &AstForeignReference,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
        keys: &[ColumnName],
    ) -> Result<Self, AnalysisError> {
        Self::from_ast_foreign_reference_in(ast, context, table, name, keys, None::<&Table>)
    }

    pub(crate) fn from_ast_foreign_reference_in(
        ast: &AstForeignReference,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &str,
        keys: &[ColumnName],
        pending: Option<&impl TableDeclaration>,
    ) -> Result<Self, AnalysisError> {
        #[cfg(feature = "sqlite")]
        for column in keys {
            Self::report_ast_ignored_matches(ast, context, table, column)?;
        }
        let requested = TableName::from(FullName::from_ast_name(ast.table())?);
        let explicit = Self::referenced_columns_from_ast(ast);
        let (binding, target_columns, target_valid) = if let Some(pending) = pending {
            ForeignKeyTarget::resolve_declared_reference(
                context,
                &requested,
                explicit.as_deref(),
                pending,
                false,
            )?
        } else {
            let binding = ForeignKeyTarget::resolve_relation(context, &requested)?;
            let (columns, valid) =
                binding.referenced_columns(context, &requested, explicit.as_deref())?;
            (binding, columns, valid)
        };
        let source_valid = if let Some(pending) = pending {
            pending.check_reference_columns(context, table, keys)?
        } else {
            true
        };
        let mut constraint = ForeignKeyConstraint::new(name, binding, keys, &target_columns)
            .with_attributes(
                ast.match_type().as_ref(),
                ast.delete_action().as_ref(),
                ast.update_action().as_ref(),
                ast.deferrability().as_ref(),
                ast.validity().as_ref(),
            );
        constraint.retain_omitted_target_columns(explicit.is_none());
        constraint.restrict_reference_application(source_valid && target_valid);
        Ok(Self::foreign(&constraint))
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn report_ast_ignored_matches(
        ast: &AstForeignReference,
        context: &mut impl ParseContext,
        table: &TableName,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        for name in ast.ignored_matches() {
            context.report_analysis_problem(
                AnalysisProblem::sqlite_ignores_match_option_in_fk_constraint(table, column, name),
            )?;
        }
        Ok(())
    }

    pub(crate) fn referenced_columns_from_ast(
        ast: &AstForeignReference,
    ) -> Option<Vec<ColumnName>> {
        if ast.columns().is_empty() {
            None
        } else {
            Some(
                ast.columns()
                    .iter()
                    .map(|key| ColumnName::from(key.as_str()))
                    .collect(),
            )
        }
    }
}

impl Constraint {
    fn bind_ast_temporal_foreign_key(
        &mut self,
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        pending: Option<&impl TableDeclaration>,
    ) -> Result<(), AnalysisError> {
        let Self::Foreign(key) = self else {
            return Ok(());
        };
        let source_period = ast.extras().fk_with_period();
        let target_period = ast.extras().pk_with_period();
        let AstColumnConstraint::ForeignKey(reference) = ast.constraint() else {
            return Ok(());
        };
        let primary_only = reference.columns().is_empty();
        if !primary_only && !source_period && !target_period {
            return Ok(());
        }
        if !primary_only && source_period != target_period {
            context.report_analysis_problem(AnalysisProblem::ForeignKeyPeriodMismatch)?;
            key.bind_temporal_key(None);
            return Ok(());
        }
        let pending_target = pending.filter(|table| key.target_table_id() == Some(table.id()));
        let identity = key.temporal_key_name(context, pending_target, primary_only);
        if !source_period && !target_period {
            if identity.is_some() {
                context.report_analysis_problem(AnalysisProblem::ForeignKeyPeriodMismatch)?;
                key.bind_temporal_key(identity);
                key.restrict_reference_application(false);
            }
            return Ok(());
        }
        if identity.is_none() && key.reference_validation_passed() {
            let target = if let Some(table) = pending_target {
                Some(table.name().clone())
            } else {
                key.target_table(context)
            };
            if let Some(target) = target {
                context.report_analysis_problem(AnalysisProblem::ForeignKeyTemporalKeyMissing(
                    (&target).into(),
                ))?;
            }
        }
        key.bind_temporal_key(identity);
        if reference
            .delete_action()
            .as_ref()
            .is_some_and(|action| *action != ForeignKeyAction::NoAction)
            || reference
                .update_action()
                .as_ref()
                .is_some_and(|action| *action != ForeignKeyAction::NoAction)
        {
            context.report_analysis_problem(AnalysisProblem::ForeignKeyTemporalAction)?;
            key.restrict_reference_application(false);
        }
        Ok(())
    }

    pub(crate) fn from_ast_declared_foreign_key(
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
        table: &impl TableDeclaration,
    ) -> Result<Option<Self>, AnalysisError> {
        let result = Self::from_ast_column_foreign_key(
            ast.constraint(),
            context,
            table,
            ast.name().as_deref().unwrap_or_default(),
            &Self::columns_from_ast(ast),
        )?;
        if let Some(mut constraint) = result {
            let columns = Self::delete_columns_from_ast(ast);
            let valid = table.check_reference_columns(context, table.name(), &columns)?;
            constraint.restrict_reference_application(valid);
            constraint.set_foreign_key_delete_columns(&columns);
            constraint.bind_ast_temporal_foreign_key(ast, context, Some(table))?;
            Ok(Some(constraint))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn delete_columns_from_ast(ast: &AstTableConstraint) -> Vec<ColumnName> {
        ast.extras()
            .delete_columns()
            .iter()
            .map(|key| ColumnName::from(key.as_str()))
            .collect()
    }

    pub(crate) fn columns_from_ast(ast: &AstTableConstraint) -> Vec<ColumnName> {
        ast.keys()
            .iter()
            .map(|key| ColumnName::from(key.as_str()))
            .collect()
    }

    pub(crate) fn from_ast_column_foreign_key(
        ast: &AstColumnConstraint,
        context: &mut impl ParseContext,
        table: &impl TableDeclaration,
        name: &str,
        keys: &[ColumnName],
    ) -> Result<Option<Self>, AnalysisError> {
        let AstColumnConstraint::ForeignKey(reference) = ast else {
            return Ok(None);
        };
        Self::from_ast_foreign_reference_in(
            reference,
            context,
            table.name(),
            name,
            keys,
            Some(table),
        )
        .map(Some)
    }
}

#[cfg(test)]
mod temporal_foreign_key_tests {
    use crate::{
        context::{ParseContext, TableInfoRead},
        names::{ColumnName, FullName, SchemaName},
        sem::{TypeCategory, TypeDefinition, TypeReference},
        test_helpers,
        test_helpers::TestParseContext,
    };

    #[test]
    fn period_foreign_key_retains_its_target_key() {
        let mut base = TestParseContext::default().with_postgres_version("18");
        base.set_search_path(&[SchemaName::from("a")]);
        let range = FullName::with_schema("pg_catalog", "daterange");
        base.setup_type(TypeReference::concrete_type_ref(&range, false));
        base.set_get_type_impl_result(
            &range,
            &TypeDefinition::builtin_with_category(&range, TypeCategory::try_from('R').ok(), None),
        );
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_child(&base.freeze()),
            "CREATE TABLE a.parent (a daterange, b daterange,
             CONSTRAINT span_key PRIMARY KEY (a, b WITHOUT OVERLAPS))",
        );
        let context = test_helpers::foreign_keys_apply(
            context,
            "CREATE TABLE a.child (a daterange, b daterange,
             CONSTRAINT span_reference FOREIGN KEY (a, PERIOD b) REFERENCES a.parent)",
        );

        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let parent = context
            .get_table_impl(&FullName::with_schema("a", "parent"))
            .unwrap();
        let key = parent.constraint("span_key").unwrap();
        assert_eq!(key.period_column(), Some(&ColumnName::from("b")));
        assert_eq!(
            key.implicit_changes(parent.name()).unwrap()[0]
                .clone()
                .into_index()
                .access_method(),
            "gist"
        );
        let child = context
            .get_table_impl(&FullName::with_schema("a", "child"))
            .unwrap();
        let reference = child
            .constraint("span_reference")
            .unwrap()
            .as_foreign_key()
            .unwrap();
        assert_eq!(
            reference.target_table(&context),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert_eq!(reference.temporal_key(), Some(Some("span_key")));
    }
}
