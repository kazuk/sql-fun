//! Analysis owned by the semantic definitions in this module.

use crate::{
    ast::{Column as AstColumn, ColumnConstraint as AstColumnConstraint, Dialect as AstDialect},
    context::ParseContext,
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckColumnConstraint, CheckConstraint, ColumnCollection,
        ColumnConstraint, ColumnDefinition, CommonType, ConstraintNames, CreateNullability,
        DeclaredNullability, GeneratedColumnConstraint, ScalarAnalysisContext, SemScalarExpr,
        SemanticVisitor, TableId, TypeReference, WithTypmod,
        create_table::generated_sequences::GeneratedSequences, problem::AlterColumnProblem,
        search_path::postgres_local_name,
    },
};

impl ColumnDefinition {
    #[cfg(test)]
    pub(crate) fn from_ast_and_report<TContext: ParseContext>(
        ast: &AstColumn,
        mut context: TContext,
        table: &TableName,
    ) -> Result<(Self, TContext), AnalysisError> {
        context.begin_parameter_type_analysis();
        let result = Self::from_ast_standalone(ast, &mut context, table);
        let column = context.finish_analysis(result)?;
        Ok((column, context))
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[cfg(test)]
mod test_analyze_sqlite_column_definition_collects_constraints {
    use crate::test_helpers::create_table_statement;

    use crate::{
        ast::Table,
        names::{FullName, TableName},
        sem::{
            SemScalarExpr,
            create_table::column_def::{ColumnConstraint, ColumnDefinition},
        },
        test_helpers::setup_context,
    };

    use ::assert_matches::assert_matches;

    #[rstest::rstest]
    fn analyze_sqlite_column_definition_collects_constraints(create_table_statement: Table) {
        let table_name = TableName::from(
            FullName::from_ast_name(create_table_statement.name())
                .expect("table name should convert into semantic table name"),
        );
        let mut context = setup_context();

        let (id_col, new_context) = ColumnDefinition::from_ast_and_report(
            &create_table_statement.columns()[0],
            context,
            &table_name,
        )
        .expect("id column should analyze");
        context = new_context;
        assert_eq!(id_col.constraints().len(), 3);
        assert_matches!(id_col.constraints()[0], ColumnConstraint::PrimaryKey(_));
        assert_matches!(id_col.constraints()[1], ColumnConstraint::Nullability(_));
        assert_matches!(id_col.constraints()[2], ColumnConstraint::Unique(_));
        assert_eq!(id_col.is_not_null(), Some(true));

        let (name_col, new_context) = ColumnDefinition::from_ast_and_report(
            &create_table_statement.columns()[1],
            context,
            &table_name,
        )
        .expect("name column should analyze");
        context = new_context;
        assert_eq!(name_col.constraints().len(), 2);
        let Some(default) = &name_col.constraints()[0].as_default() else {
            panic!("expected string default constraint");
        };
        let Some(const_value) = default.expr().as_const() else {
            panic!("expect const string")
        };
        let Some(value) = const_value.as_string() else {
            panic!("expect const string")
        };
        assert_eq!(value, "guest");

        let Some(collate) = &name_col.constraints()[1].as_collate() else {
            panic!("expected collate constraint")
        };
        assert_eq!(collate.collation_name(), "nocase");

        let (active_col, new_context) = ColumnDefinition::from_ast_and_report(
            &create_table_statement.columns()[2],
            context,
            &table_name,
        )
        .expect("active column should analyze");
        context = new_context;
        assert_eq!(active_col.constraints().len(), 1);

        let Some(check_constraint) = &active_col.constraints()[0].as_check() else {
            panic!("expected check constraint")
        };
        assert_matches!(check_constraint.expr(), SemScalarExpr::Boolean(_));

        let (created_at_col, context) = ColumnDefinition::from_ast_and_report(
            &create_table_statement.columns()[3],
            context,
            &table_name,
        )
        .expect("created_at column should analyze");
        assert_eq!(created_at_col.constraints().len(), 1);
        let Some(default) = &created_at_col.constraints()[0].as_default() else {
            panic!("default constraint")
        };
        let Some(sql_value) = default.expr().as_sql_value() else {
            panic!("expected SqlValue")
        };
        let Ok(time_prec) = sql_value.as_current_timestamp() else {
            panic!("expected current_timestamp")
        };
        assert!(time_prec.is_none());

        assert_eq!(context.reported_problem_count(), 0);
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[cfg(test)]
mod test_analyze_sqlite_column_definition_reports_unknown_collation {
    use crate::test_helpers::parse_create_table;

    use crate::{
        names::{FullName, TableName},
        sem::{ColumnConstraint, ColumnDefinition},
        test_helpers::setup_context,
    };

    #[test]
    fn analyze_sqlite_column_definition_reports_unknown_collation() {
        let sql = "create table users (name text collate custom)";
        let create_table = parse_create_table(sql);
        let table_name = TableName::from(
            FullName::from_ast_name(create_table.name())
                .expect("table name should convert into semantic table name"),
        );

        let (column_def, context) = ColumnDefinition::from_ast_and_report(
            &create_table.columns()[0],
            setup_context(),
            &table_name,
        )
        .expect("column definition should analyze");

        assert_eq!(column_def.constraints().len(), 1);
        match &column_def.constraints()[0] {
            ColumnConstraint::Collate(collate) => {
                assert_eq!(collate.collation_name(), "custom")
            }
            _ => panic!("expected collate constraint"),
        }
        assert_eq!(context.reported_problem_count(), 1);
    }
}

impl ColumnDefinition {
    pub(crate) fn from_ast_standalone(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        let mut column = Self::from_ast(ast, context, table)?;
        let canonical = context
            .resolve_table_name(table)
            .unwrap_or_else(|| table.clone());
        let mut names = ConstraintNames::default();
        ConstraintNames::reserve_ast_column(ast, context, &mut names);
        Self::resolve_ast_inline_checks(ast, context, &canonical, None, &mut names, &mut column)?;
        Ok(column)
    }

    pub(crate) fn from_ast(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        let mut column = Self::declare(ast, context, table)?;
        let name = ColumnName::from(ast.name().as_str());
        Self::resolve_ast_constraints(ast, context, table, &name, &mut column)?;
        Ok(column)
    }

    pub(crate) fn declare(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<Self, AnalysisError> {
        let name = ColumnName::from(ast.name().as_str());
        let type_ref = Self::type_from_ast(ast, context, table, &name)?;
        let mut column = Self::new(&Some(name), type_ref.as_ref(), ast.not_null(), &[]);
        Self::retain_ast_declaration(ast, context, &mut column)?;
        Ok(column)
    }

    pub(crate) fn type_from_ast(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &ColumnName,
    ) -> Result<Option<TypeReference>, AnalysisError> {
        let type_ref = if let Some(ty) = &ast.type_name() {
            let type_name = FullName::from_ast_name(ty.name())?;
            let resolved = if context.dialect() == AstDialect::sqlite() {
                context
                    .get_type(&type_name)
                    .map(|_| TypeReference::from_full_name(type_name.clone()))
            } else if let Ok(local) = postgres_local_name(ty.name().parts(), context) {
                context.resolve_bound_type(&TypeReference::concrete_type_ref(
                    &local,
                    !ty.array_bounds().is_empty(),
                ))
            } else {
                None
            };
            if resolved.is_some() {
                resolved
            } else {
                context.report_analysis_problem(AnalysisProblem::column_type_not_found(
                    table, name, &type_name,
                ))?;
                None
            }
        } else {
            None
        };
        Ok(type_ref)
    }

    pub(crate) fn retain_ast_declaration(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        column: &mut Self,
    ) -> Result<(), AnalysisError> {
        if context.dialect() == AstDialect::postgres() {
            if let Some(type_name) = &ast.type_name() {
                column.retain_requested_type(&WithTypmod::<TypeReference>::from_ast_declaration(
                    type_name,
                    column.get_type(),
                    context,
                )?);
            }
            let lookup = FullName::from_optional_ast_name(ast.collation())?
                .map(|name| context.lookup_collation(&name));
            column.validate_collation(context, lookup.as_ref())?;
        }
        Ok(())
    }

    pub(crate) fn resolve_ast_constraints(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &ColumnName,
        column: &mut Self,
    ) -> Result<(), AnalysisError> {
        Self::resolve_constraints_in(ast, context, table, name, column, None)
    }
    pub(crate) fn resolve_constraints_in(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &ColumnName,
        column: &mut Self,
        scope: Option<&ScalarAnalysisContext<'_>>,
    ) -> Result<(), AnalysisError> {
        for (position, constraint) in ast.constraints().iter().enumerate() {
            if let Some(name) = constraint.name() {
                LocalName::from(name.as_str()).lint_identifier_length(context)?;
            }
            // CHECK needs the complete row, which is declared before expression analysis.
            if constraint.is_check() {
                continue;
            }
            // Enforcement is applied to its owning CHECK during expression analysis.
            if matches!(constraint.constraint(), AstColumnConstraint::Enforcement(_)) {
                continue;
            }
            let mut resolved = Self::resolve_column_constraint(
                constraint.constraint(),
                context,
                table,
                name,
                scope,
            )?;
            if let ColumnConstraint::Nullability(nullability) = &mut resolved {
                nullability.retain_declaration(
                    constraint.name().as_deref(),
                    constraint.extras().no_inherit(),
                );
                if context.dialect() != AstDialect::sqlite()
                    || nullability.is_not_null()
                    || column.explicit_not_null().is_none()
                {
                    column.set_not_null(Some(nullability.is_not_null()));
                }
            }
            if let ColumnConstraint::ForeignKey(key) = &mut resolved {
                key.retain_name(constraint.name().as_deref());
                if context.dialect() == AstDialect::postgres() {
                    key.retain_postgres_deferrability(&ast.constraints()[position + 1..]);
                }
            }
            column.apply_resolved_constraint(resolved, context, table, name)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[cfg(feature = "sqlite")]
mod sqlite_nullability_tests {
    use crate::{
        ast::Dialect,
        names::{ColumnName, FullName, TableName},
        test_helpers::{checks_apply, checks_context},
    };

    #[rstest::rstest]
    #[case("NULL NOT NULL", true)]
    #[case("NOT NULL NULL", true)]
    #[case("NULL NULL", false)]
    #[case("PRIMARY KEY NULL", false)]
    #[case("NULL PRIMARY KEY", false)]
    fn sqlite_accumulates_explicit_not_null(
        #[case] declaration: &str,
        #[case] expected: bool,
    ) -> testresult::TestResult {
        let sql = format!("CREATE TABLE t(id integer {declaration})");
        let oracle = rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch(&sql)?;
        let actual: bool = oracle.query_row(
            r#"SELECT "notnull" FROM pragma_table_info('t')"#,
            [],
            |row| row.get(0),
        )?;
        assert_eq!(actual, expected);
        let pair = checks_apply(checks_context(Dialect::sqlite()), &sql)?;
        assert!(pair.context().problems().is_empty());
        let table = pair
            .context()
            .as_catalog()
            .get_table(&TableName::from(FullName::with_schema("public", "t")))
            .unwrap();
        assert_eq!(
            table
                .get_column_def(&ColumnName::from("id"))
                .unwrap()
                .is_not_null(),
            Some(expected)
        );
        Ok(())
    }
}

impl ColumnDefinition {
    fn resolve_column_constraint(
        constraint: &AstColumnConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &ColumnName,
        scope: Option<&ScalarAnalysisContext<'_>>,
    ) -> Result<ColumnConstraint, AnalysisError> {
        if let (Some(scope), AstColumnConstraint::Generated(expression, mode)) = (scope, constraint)
        {
            return Ok(ColumnConstraint::generated(
                GeneratedColumnConstraint::resolve_in(
                    context,
                    table,
                    name,
                    expression,
                    mode.clone(),
                    scope,
                )?,
            ));
        }
        ColumnConstraint::from_ast(constraint, context, table, name)
    }

    fn apply_resolved_constraint(
        &mut self,
        constraint: ColumnConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
        name: &ColumnName,
    ) -> Result<(), AnalysisError> {
        if context.dialect() == AstDialect::sqlite() {
            if let Some(default) = constraint.as_default() {
                self.set_default(default.expr());
            }
        } else if let Some(fk) = constraint.as_foreign_key()
            && let Some(col_type) = self.get_type()
            && let Some(pk_table) = fk.primary_key_table(context)
            && let Some(pk_column) = fk.primary_key_column()
            && let Some(pk_type) = fk.primary_key_column_type()
            && col_type != pk_type
        {
            context.report_analysis_problem(AnalysisProblem::foreign_key_column_type_mismatch(
                table, name, col_type, &pk_table, pk_column, pk_type,
            ))?;
        }
        self.push_constraint(constraint);
        Ok(())
    }
}

impl ColumnDefinition {
    pub(crate) fn validate_create_nullability(
        &mut self,
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
        table_primary_key: bool,
    ) -> Result<(), AnalysisError> {
        let name = ColumnName::from(ast.name().as_str());
        match DeclaredNullability::from_ast(ast).create_outcome(context, table_primary_key) {
            CreateNullability::Valid => {}
            CreateNullability::Conflict => {
                self.reject_declaration();
                context.report_problem(AnalysisProblem::ColumnNullabilityConflict(
                    table.into(),
                    (&name).into(),
                ))?;
            }
            CreateNullability::PrimaryKeyOverridesNull => {
                context.report_problem(AnalysisProblem::PrimaryKeyOverridesNull(
                    table.into(),
                    (&name).into(),
                ))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod explicit_nullability_tests {
    use crate::{
        ast::Dialect,
        names::{ColumnName, FullName, TableName},
        test_helpers::{checks_apply, scalar_catalog, schema_from_base},
    };
    use ::sql_fun_core::analysis_problem::{DiagnosticMessage, DiagnosticSeverity};

    #[rstest::rstest]
    #[case("17", "NULL NOT NULL", Some("column_nullability_conflict"), false)]
    #[case("18", "NOT NULL NULL", Some("column_nullability_conflict"), false)]
    #[case("15", "PRIMARY KEY NULL", Some("primary_key_overrides_null"), true)]
    #[case("16", "PRIMARY KEY NULL", Some("primary_key_overrides_null"), true)]
    #[case("17", "PRIMARY KEY NULL", Some("primary_key_overrides_null"), true)]
    #[case("17", "NULL PRIMARY KEY", Some("primary_key_overrides_null"), true)]
    #[case("18", "PRIMARY KEY NULL", Some("column_nullability_conflict"), false)]
    #[case("19", "NULL PRIMARY KEY", Some("column_nullability_conflict"), false)]
    #[case(
        "17",
        "NULL, PRIMARY KEY (id)",
        Some("primary_key_overrides_null"),
        true
    )]
    #[case(
        "18",
        "NULL, PRIMARY KEY (id)",
        Some("primary_key_overrides_null"),
        true
    )]
    #[case(
        "19",
        "NULL, PRIMARY KEY (id)",
        Some("primary_key_overrides_null"),
        true
    )]
    #[case("18", "NOT NULL NOT NULL", None, true)]
    #[case("18", "PRIMARY KEY", None, true)]
    fn retained_outcome_and_catalog(
        #[case] version: &str,
        #[case] declaration: &str,
        #[case] code: Option<&str>,
        #[case] applicable: bool,
    ) -> testresult::TestResult {
        let base = scalar_catalog(Dialect::postgres()).with_postgres_version(version);
        let context = schema_from_base(base, std::path::Path::new("nullability.sql"));
        let pair = checks_apply(
            context,
            &format!("CREATE TABLE t(id integer {declaration})"),
        )?;
        let table = pair.ast().as_create_table().unwrap();
        assert_eq!(table.declarations_can_apply(), applicable);
        assert_eq!(
            table
                .get_column_def(&ColumnName::from("id"))
                .unwrap()
                .declaration_can_apply(),
            applicable
        );
        let problems = pair.context().problems();
        assert_eq!(
            problems.iter().map(|p| p.code()).collect::<Vec<_>>(),
            code.into_iter().collect::<Vec<_>>()
        );
        if let Some(problem) = problems.first() {
            assert_eq!(
                problem.severity(),
                if applicable {
                    DiagnosticSeverity::Warning
                } else {
                    DiagnosticSeverity::Error
                }
            );
            if applicable {
                assert!(problem.diagnostic_message().contains("NOT NULL"));
            }
        }
        let catalog = pair
            .context()
            .as_catalog()
            .get_table(&TableName::from(FullName::with_schema("public", "t")));
        assert_eq!(catalog.is_some(), applicable);
        if let Some(table) = catalog {
            assert_eq!(
                table
                    .get_column_def(&ColumnName::from("id"))
                    .unwrap()
                    .is_not_null(),
                Some(true)
            );
        }
        let mut context = pair.into_context();
        context.discard_diagnostics();
        let next = checks_apply(context, "CREATE TABLE next_table(id integer)")?;
        assert!(
            next.context()
                .as_catalog()
                .get_table(&TableName::from(FullName::with_schema(
                    "public",
                    "next_table"
                )))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn rejected_table_does_not_publish_generated_sequence() -> testresult::TestResult {
        let base = scalar_catalog(Dialect::postgres()).with_postgres_version("18");
        let context = schema_from_base(base, std::path::Path::new("nullability.sql"));
        let pair = checks_apply(
            context,
            "CREATE TABLE t(id serial, bad integer NULL NOT NULL)",
        )?;
        assert!(
            !pair
                .ast()
                .as_create_table()
                .unwrap()
                .declarations_can_apply()
        );
        assert!(
            pair.context()
                .as_catalog()
                .get_table(&TableName::from(FullName::with_schema("public", "t")))
                .is_none()
        );
        assert!(
            pair.context()
                .as_catalog()
                .get_sequence_impl(&FullName::with_schema("public", "t_id_seq"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn discarded_diagnostic_does_not_allow_catalog_creation() -> testresult::TestResult {
        use crate::{
            ast::StatementNode,
            sem::CreateTable,
            test_helpers::{ownership_statement, source_span},
        };
        let base = scalar_catalog(Dialect::postgres()).with_postgres_version("18");
        let mut context = schema_from_base(base, std::path::Path::new("nullability.sql"));
        let StatementNode::Table(ast) =
            ownership_statement("CREATE TABLE t(id integer NULL NOT NULL)")?
        else {
            panic!("CREATE TABLE expected");
        };
        let table = CreateTable::from_ast(&ast, &mut context, &source_span())?;
        assert_eq!(context.discard_diagnostics().len(), 1);
        assert!(!table.declarations_can_apply());
        assert!(table.prepare_creation(&mut context)?.is_none());
        assert!(
            context
                .as_catalog()
                .get_table(&TableName::from(FullName::with_schema("public", "t")))
                .is_none()
        );
        Ok(())
    }
}

impl ColumnDefinition {
    pub(crate) fn from_ast_serial(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        table: &TableName,
        temporary: bool,
        sequences: &mut GeneratedSequences,
    ) -> Result<Self, AnalysisError> {
        let Some(integer) = GeneratedSequences::integer_for_ast_column(ast, context) else {
            return Self::from_ast(ast, context, table);
        };
        let expanded = ast.serial_expansion(integer);
        let valid = GeneratedSequences::validate_ast_column(ast, context)?;
        let mut column = Self::from_ast(&expanded, context, table)?;
        if !valid {
            column.reject_declaration();
            return Ok(column);
        }
        let owner = TableName::from(context.creation_name(table.full_name(), temporary)?);
        let (sequence_name, sequence_id) = sequences.stage(context, &owner, ast.name(), temporary);
        let name = ColumnName::from(ast.name().as_str());
        let not_null = AstColumnConstraint::serial_not_null();
        column.push_constraint(ColumnConstraint::from_ast(
            &not_null, context, table, &name,
        )?);
        column.set_not_null(Some(true));
        let default = AstColumnConstraint::serial_default(&sequence_name);
        let mut default = ColumnConstraint::from_ast(&default, context, table, &name)?;
        if let ColumnConstraint::Default(default) = &mut default {
            default.bind_serial_sequence(sequence_id)?;
        }
        column.push_constraint(default);
        Ok(column)
    }
}

#[cfg(test)]
mod serial_catalog_tests {
    use crate::{
        context::ParseContext,
        names::{ColumnName, FullName},
        sem::{PgBuiltInType, TypeReference},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[rstest::rstest]
    #[case::smallserial(
        "smallserial",
        TypeReference::from_full_name(FullName::with_schema("pg_catalog", "int2"))
    )]
    // Timed-out test serial2 was removed in 65f5ccbb13e0.
    #[case::serial("serial", PgBuiltInType::int4())]
    // Timed-out test serial4 was removed in 65f5ccbb13e0.
    // Timed-out test bigserial was removed in 65f5ccbb13e0.
    // Timed-out test serial8 was removed in 65f5ccbb13e0.
    #[case::quoted(r#""serial""#, PgBuiltInType::int4())]
    fn retains_serial_effects(
        #[case] spelling: &str,
        #[case] expected: TypeReference,
    ) -> testresult::TestResult {
        let pair = apply_ownership_sql(
            test_helpers::serial_context(),
            &format!("CREATE TABLE users(id {spelling})"),
        )?;
        let table = pair.ast().as_create_table().unwrap();
        assert!(table.declarations_can_apply());
        let column = table
            .declared_columns()
            .find_column(&ColumnName::from("id"), false)
            .unwrap();
        assert_eq!(column.get_type(), Some(&expected));
        assert_eq!(column.is_not_null(), Some(true));
        let default = column.serial_default_expression().unwrap();
        assert_eq!(
            default.function_dependency(),
            Some(&FullName::with_schema("pg_catalog", "nextval"))
        );
        assert!(table.primary_key_columns().is_empty());
        let context = pair.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let sequence = context
            .as_catalog()
            .get_sequence_impl(&FullName::with_schema("public", "users_id_seq"))
            .unwrap();
        assert_eq!(
            sequence.owned_by(&context),
            Some(&FullName::with_schema("public", "users"))
        );
        let identity = sequence.name().clone();
        let frozen = context.freeze();
        assert!(frozen.catalog().get_sequence_impl(&identity).is_some());
        Ok(())
    }
}

impl ColumnDefinition {
    pub(crate) fn resolve_ast_inline_checks(
        ast: &AstColumn,
        context: &mut impl ParseContext,
        target: &TableName,
        table: Option<(&ColumnCollection, TableId)>,
        names: &mut ConstraintNames,
        column: &mut Self,
    ) -> Result<(), AnalysisError> {
        if !CheckColumnConstraint::has_ast_column_checks(ast) {
            return Ok(());
        }
        let scope = if let Some((columns, id)) = table {
            ScalarAnalysisContext::declared_table(columns, id, target)
        } else {
            ScalarAnalysisContext::column_declaration(context, target, column)
        };
        let name = ColumnName::from(ast.name().as_str());
        let mut index = 0;
        let mut definitions = ast.constraints().iter().peekable();
        while let Some(definition) = definitions.next() {
            if definition.is_check() {
                let mut check =
                    CheckConstraint::from_ast_expression(definition, context, &scope, false)?;
                if let Some(AstColumnConstraint::Enforcement(enforced)) =
                    definitions.peek().map(|next| next.constraint())
                {
                    check.set_enforcement(*enforced);
                }
                if !names.reserve(check.name()) {
                    check.reject_duplicate_name(context)?;
                }
                let check = CheckColumnConstraint::from_analyzed(target, &name, &check);
                column.insert_inline_check(index, &ColumnConstraint::check(check));
            }
            if !matches!(definition.constraint(), AstColumnConstraint::Enforcement(_)) {
                index += 1;
            }
        }
        Ok(())
    }
}

impl ColumnDefinition {
    pub(crate) fn accepts_expression(
        &self,
        context: &impl ParseContext,
        expression: &SemScalarExpr,
    ) -> bool {
        Self::accepts_assignment(self.get_type(), context, expression)
    }

    fn accepts_assignment(
        target: Option<&TypeReference>,
        context: &impl ParseContext,
        expression: &SemScalarExpr,
    ) -> bool {
        if context.dialect() == AstDialect::postgres() {
            match (SemScalarExpr::common_type_input(expression), target) {
                (Some(source), Some(target)) => {
                    source == CommonType::unknown()
                        || source.assignment_match_context(target, context).is_some()
                }
                _ => false,
            }
        } else {
            true
        }
    }
    pub(crate) fn validate_added_default(
        &mut self,
        context: &mut impl ParseContext,
        table: &TableName,
    ) -> Result<(), AnalysisError> {
        let Some(expression) = self.default_expression() else {
            return Ok(());
        };
        if !Self::accepts_default(self.get_type(), context, expression)? {
            self.reject_declaration();
            context.report_problem(AnalysisProblem::alter_column(
                table,
                self.name().as_ref().expect("declared column"),
                &AlterColumnProblem::add_default(),
            ))?;
        }
        Ok(())
    }

    pub(crate) fn default_target_problem(&self) -> Option<AlterColumnProblem> {
        if self.has_identity() {
            Some(AlterColumnProblem::identity_default())
        } else if self.has_generation() {
            Some(AlterColumnProblem::generated_default())
        } else {
            None
        }
    }

    pub(crate) fn default_expression_problem(
        target: Option<&TypeReference>,
        context: &impl ParseContext,
        expression: &SemScalarExpr,
    ) -> Result<Option<AlterColumnProblem>, AnalysisError> {
        if !Self::accepts_default(target, context, expression)? {
            let target = target.map_or_else(
                || "the column type".to_owned(),
                |ty| ty.diagnostic_type(context).to_string(),
            );
            return Ok(Some(AlterColumnProblem::set_default(&target)));
        }
        Ok(None)
    }

    fn accepts_default(
        target: Option<&TypeReference>,
        context: &impl ParseContext,
        expression: &SemScalarExpr,
    ) -> Result<bool, AnalysisError> {
        let mut validation = DefaultValidation {
            context,
            valid: true,
        };
        expression.visit(&mut validation)?;
        Ok(validation.valid && Self::accepts_assignment(target, context, expression))
    }
}

struct DefaultValidation<'a, C> {
    context: &'a C,
    valid: bool,
}
impl<C: ParseContext> SemanticVisitor for DefaultValidation<'_, C> {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn enter_query(&mut self) {
        self.valid = false;
    }
    fn expression(&mut self, expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        self.valid &= expression.permits_schema_default(self.context);
        if let Some(collate) = expression.as_collate() {
            self.valid &= collate.can_apply(self.context);
        }
        Ok(())
    }
}
impl ColumnDefinition {
    pub(crate) fn resolve_foreign_constraints(
        &mut self,
        syntax: &AstColumn,
        context: &mut impl ParseContext,
        target: &TableName,
        name: &ColumnName,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<bool, AnalysisError> {
        let required = self.is_not_null() == Some(true);
        let serial = GeneratedSequences::integer_for_ast_column(syntax, context).is_some();
        if !serial {
            Self::resolve_constraints_in(syntax, context, target, name, self, Some(scope))?;
        }
        let permitted = self.permits_foreign_declaration();
        if !permitted {
            self.reject_declaration();
        }
        if required || self.has_identity() {
            self.set_not_null(Some(true));
        }
        if !serial {
            self.validate_added_default(context, target)?;
        }
        Ok(permitted)
    }
}
