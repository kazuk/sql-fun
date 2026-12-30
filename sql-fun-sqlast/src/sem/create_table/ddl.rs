//! Analysis owned by the semantic definitions in this module.

mod drop_table;

pub(crate) use self::drop_table::PostgresDropTable;

use crate::{
    AstAndContextPair,
    ast::{
        Column as AstColumn, ColumnConstraint as AstColumnConstraint, Dialect as AstDialect,
        DropTable as AstDropTable, ForeignReference as AstForeignReference, Table as AstTable,
        TableConstraint as AstTableConstraint,
    },
    context::ParseContext,
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AccessMethodDefinition, AnalysisError, AnalysisProblem, CheckColumnConstraint,
        CheckConstraint, ColumnConstraint, ColumnDefinition, Constraint, ConstraintNames,
        CreateTable, DropTable, EngineFeatureValidation, ExclusionConstraint,
        ForeignKeyColumnConstraint, ForeignKeyIndexScope, ForeignKeyTarget, Kind, QueryProblem,
        ScalarAnalysisContext, SemAst, SourcePathWithSpan, TypeReference,
        create_table::generated_sequences::GeneratedSequences,
        problem::CreationProblem,
        search_path::{DatabaseNameError, postgres_local_name},
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;

struct DeclaredKey<'a> {
    syntax: &'a AstTableConstraint,
    column: Option<&'a str>,
    following: &'a [AstTableConstraint],
}

impl<'a> DeclaredKey<'a> {
    fn ordered(ast: &'a AstTable, postgres: bool) -> Vec<Self> {
        let mut keys = Vec::new();
        for constraint in ast
            .constraints()
            .iter()
            .filter(|c| c.constraint().is_unique_key())
        {
            keys.push(Self {
                syntax: constraint,
                column: None,
                following: &[],
            });
        }
        for column in ast.columns() {
            for (pos, syntax) in column.constraints().iter().enumerate() {
                if syntax.constraint().is_unique_key() && (postgres || syntax.name().is_some()) {
                    keys.push(Self {
                        syntax,
                        column: Some(column.name()),
                        following: &column.constraints()[pos + 1..],
                    });
                }
            }
        }
        if postgres {
            // The common AST separates inline and table declarations. Restore their
            // relative order, with PostgreSQL's primary index materialized first.
            keys.sort_by_key(|key| {
                (
                    !matches!(key.syntax.constraint(), AstColumnConstraint::PrimaryKey(..)),
                    key.syntax.extras().location(),
                )
            });
        }
        keys
    }

    fn resolve(
        &self,
        table: &CreateTable,
        context: &mut impl ParseContext,
    ) -> Result<Constraint, AnalysisError> {
        let Some(column) = self.column else {
            return Constraint::from_ast_declared_key(self.syntax, context, table)?
                .ok_or_else(|| AnalysisError::unexpected_input_error("declared key"));
        };
        let mut key = Constraint::from_ast_column_table(
            self.syntax.constraint(),
            context,
            table.name(),
            self.syntax.name().as_deref().unwrap_or_default(),
            &[ColumnName::from(column)],
        )?;
        key.mark_inline_key();
        key.retain_key_tablespace(self.syntax.extras().tablespace().as_deref());
        key.bind_index(table.declared_columns(), context);
        key.retain_key_deferrability(Constraint::ast_inline_key_is_deferrable(
            self.syntax,
            self.following,
        ));
        Ok(key)
    }

    fn matches(&self, other: &Self) -> bool {
        self.syntax
            .extras()
            .same_key_attributes(other.syntax.extras())
            && Constraint::inline_key_timing(self.syntax, self.following)
                == Constraint::inline_key_timing(other.syntax, other.following)
    }
}

struct InlineForeignKey<'a> {
    column: &'a str,
    reference: &'a AstForeignReference,
    constraint: &'a AstTableConstraint,
    following: &'a [AstTableConstraint],
}

impl<'a> InlineForeignKey<'a> {
    fn iter(ast: &'a AstTable) -> impl Iterator<Item = Self> {
        ast.columns().iter().flat_map(|column| {
            column
                .constraints()
                .iter()
                .enumerate()
                .filter_map(move |(position, constraint)| {
                    let AstColumnConstraint::ForeignKey(reference) = constraint.constraint() else {
                        return None;
                    };
                    Some(Self {
                        column: column.name(),
                        reference,
                        constraint,
                        following: &column.constraints()[position + 1..],
                    })
                })
        })
    }
}

impl CreateTable {
    pub(crate) fn from_ast_and_apply<TContext: ParseContext>(
        ast: &AstTable,
        context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let Some(source) = context.get_source_path_with_span().cloned() else {
            return AnalysisError::raise_unexpected_none("source span");
        };
        Self::from_ast_and_apply_at(ast, context, &source)
    }

    pub(crate) fn constraint_names_from_ast(
        ast: &AstTable,
        context: &impl ParseContext,
    ) -> ConstraintNames {
        let mut names = ConstraintNames::default();
        for definition in ast.constraints() {
            if !definition.is_check() {
                names.reserve(definition.name().as_deref().unwrap_or_default());
            }
        }
        for column in ast.columns() {
            ConstraintNames::reserve_ast_column(column, context, &mut names);
        }
        names
    }

    fn reject_target<TContext: ParseContext>(
        ast: &AstTable,
        mut context: TContext,
        source: &SourcePathWithSpan,
        error: DatabaseNameError<'_>,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let problem = match error {
            DatabaseNameError::Unknown(database) => {
                AnalysisProblem::query(QueryProblem::unknown_database(database))
            }
            DatabaseNameError::Related(_) => {
                AnalysisProblem::query_analysis(QueryAnalysisStage::Analysis, &error.to_string())
            }
            DatabaseNameError::InvalidName => {
                return AnalysisError::raise_unexpected_input("qualified name component count");
            }
        };
        context.report_analysis_problem(problem)?;
        let written = TableName::from(FullName::from_ast_name(ast.name())?);
        let mut names = Self::constraint_names_from_ast(ast, &context);
        let mut table = Self::from_ast_with_names(ast, &mut context, source, &mut names, &written)?;
        table.target_rejected = true;
        Ok(AstAndContextPair::new(
            SemAst::create_table(&table),
            context,
        ))
    }

    pub(crate) fn from_ast_and_apply_at<TContext: ParseContext>(
        ast: &AstTable,
        mut context: TContext,
        source: &SourcePathWithSpan,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        if !EngineFeatureValidation::table(ast, &mut context)? {
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        }
        let target = if context.dialect() == AstDialect::postgres() {
            match postgres_local_name(ast.name().parts(), &context) {
                Ok(local) => local,
                Err(error) => return Self::reject_target(ast, context, source, error),
            }
        } else {
            FullName::from_ast_name(ast.name())?
        };
        let name = context.creation_name(&target, ast.temporary())?;
        if !context.permits_relation_creation(
            &name,
            Kind::table(),
            ast.mode().if_not_exists(),
            false,
        )? {
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        }
        let mut names = Self::constraint_names_from_ast(ast, &context);
        if context.dialect() == AstDialect::postgres()
            && let Some(constraint) = names.first_duplicate()
        {
            context.report_problem(AnalysisProblem::creation(CreationProblem::constraint(
                &name,
                &FullName::from_local_name(constraint),
                source.span(),
            )))?;
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        }
        let method =
            match AccessMethodDefinition::resolve_table_method(ast.access_method(), &context) {
                Ok(method) => method,
                Err(message) => {
                    context.report_analysis_problem(AnalysisProblem::query_analysis(
                        QueryAnalysisStage::Analysis,
                        &message,
                    ))?;
                    return Ok(AstAndContextPair::new(
                        SemAst::unresolved_statement(),
                        context,
                    ));
                }
            };
        let mut table = Self::from_ast_with_names(
            ast,
            &mut context,
            source,
            &mut names,
            &TableName::from(target),
        )?;
        table.retain_access_method(method);
        table.name_explicit_not_null_constraints(&context, &name);
        table.retain_primary_key_not_null_names(&context, &name)?;
        if let Some(creation) = table.prepare_creation(&mut context)? {
            context = context.apply_create_table(&creation)?;
        }
        Ok(AstAndContextPair::new(
            SemAst::create_table(&table),
            context,
        ))
    }
}

#[cfg(test)]
mod qualified_target_tests {
    use crate::{
        ast::Dialect,
        context::TableInfoRead,
        names::{ColumnName, FullName},
        test_helpers,
        test_helpers::{scalar_catalog, schema_from_base},
    };
    use std::path::Path;

    #[test]
    fn qualified_table_rejection_preserves_catalog() -> testresult::TestResult {
        let metadata = ::serde_json::from_value(::serde_json::json!({
            "engine": "postgres", "dialect": "postgres", "version": "17",
            "database-name": "db"
        }))?;
        let mut base = scalar_catalog(Dialect::postgres()).with_metadata(&metadata);
        base.setup_binary(">", "int4", "int4", "bool", true);
        let context = schema_from_base(base, Path::new("dump.sql"));
        let first = test_helpers::checks_apply(context, "CREATE TABLE db.public.table1(id int4)")?;
        let local = FullName::with_schema("public", "table1");
        let table = first.ast().as_create_table().unwrap();
        assert_eq!(table.name().full_name(), &local);
        let id = table.id();
        let rejected = test_helpers::checks_apply(
            first.into_context(),
            "CREATE TABLE otherdb.public.table2(id int4 CHECK (id > 0))",
        )?;
        let failed = rejected.ast().as_create_table().unwrap();
        assert!(failed.target_rejected);
        let column = ColumnName::from("id");
        let definition = failed.get_column_at(0).unwrap();
        assert_eq!(definition.name().as_ref(), Some(&column));
        let check = definition.constraints()[0].as_check().unwrap();
        assert_eq!(
            test_helpers::table_columns(check.expr())?,
            [(failed.id(), column)]
        );
        assert!(!failed.declarations_can_apply());
        let context = rejected.into_context();
        assert_eq!(context.problems().len(), 1);
        assert_eq!(context.problems()[0].code(), "unknown_database");
        assert!(
            context
                .get_table_impl(&FullName::with_schema("public", "table2"))
                .is_none()
        );
        assert_eq!(context.get_table_impl(&local).unwrap().id(), id);
        let last = test_helpers::checks_apply(context, "CREATE TABLE public.table3(id int4)")?;
        assert!(
            last.context()
                .get_table_impl(&FullName::with_schema("public", "table3"))
                .is_some()
        );
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[cfg(test)]
mod test_analyze_create_table {
    use crate::{
        ast::{CreateTableMode, Dialect},
        context::BaseParseContext,
        names::{FullName, SchemaName, TableName},
        sem::{SemAst, SourcePathWithSpan, create_table::CreateTable as CreateTableCreateTable},
        test_helpers::{
            TestParseContext, parse_create_table, sem_builder, source_span, test_context,
        },
    };

    use ::assert_matches::assert_matches;

    use ::testresult::TestResult;

    #[rstest::rstest]
    #[case(
        "create table users(id integer, name text)",
        "users",
        CreateTableMode::Default,
        false
    )]
    #[case(
        "create table if not exists users(id integer, name text)",
        "users",
        CreateTableMode::IfNotExists,
        false
    )]
    #[case(
        "create temp table if not exists temp_test(id integer, name text)",
        "temp_test",
        CreateTableMode::IfNotExists,
        true
    )]
    fn test_analyze_create_table(
        test_context: TestParseContext,
        source_span: SourcePathWithSpan,
        #[case] sql: &str,
        #[case] table_name: &str,
        #[case] table_mode: CreateTableMode,
        #[case] temporary: bool,
    ) -> TestResult {
        let sem_builder = sem_builder();
        let mut test_context = test_context.with_dialect(Dialect::sqlite());
        test_context.set_get_search_path_result(&[SchemaName::from("main")]);

        let syntax = parse_create_table(sql);
        let (sem_ast, result_context) =
            CreateTableCreateTable::from_ast_and_apply_at(&syntax, test_context, &source_span)?
                .into_parts();
        assert_matches!(sem_ast, SemAst::CreateTable(_));
        let Some(create_table) = sem_ast.as_create_table() else {
            panic!("expect CreateTable")
        };
        assert_eq!(create_table.name(), &sem_builder.table_name(table_name));
        assert_eq!(create_table.mode(), &table_mode);
        assert_eq!(create_table.temporary(), temporary);

        let lookup_name = if temporary {
            TableName::from(FullName::with_schema("temp", table_name))
        } else {
            sem_builder.table_name(table_name)
        };
        let Some(_table_in_context) = result_context.get_table(&lookup_name) else {
            panic!("table not found in context")
        };

        Ok(())
    }
}

// Timed-out test skipped_creation_and_name_collisions_preserve_sequences was removed in 65f5ccbb13e0.
impl CreateTable {
    #[cfg(test)]
    pub(crate) fn from_ast(
        ast: &AstTable,
        context: &mut impl ParseContext,
        source: &SourcePathWithSpan,
    ) -> Result<Self, AnalysisError> {
        let mut names = Self::constraint_names_from_ast(ast, context);
        Self::from_ast_with_names(
            ast,
            context,
            source,
            &mut names,
            &TableName::from(FullName::from_ast_name(ast.name())?),
        )
    }

    fn from_ast_with_names(
        ast: &AstTable,
        context: &mut impl ParseContext,
        source: &SourcePathWithSpan,
        names: &mut ConstraintNames,
        name: &TableName,
    ) -> Result<Self, AnalysisError> {
        context.begin_parameter_type_analysis();
        let result = Self::from_resolved_target(ast, context, source, names, name);
        context.finish_analysis(result)
    }

    fn validate_generated_sequences(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if !self.declarations_can_apply() || !self.has_staged_generated_sequences() {
            return Ok(());
        }
        let name = context.creation_name(self.name().full_name(), self.temporary())?;
        let indexes = self.declared_indexes(&name)?;
        self.generated_sequences_rejected =
            !self.permits_generated_sequence_creation(context, &indexes)?;
        Ok(())
    }

    fn resolve_generated_columns(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
        pending: &[(usize, AstColumn)],
    ) -> Result<(), AnalysisError> {
        if pending.is_empty() {
            return Ok(());
        }
        let target =
            TableName::from(context.creation_name(self.name().full_name(), ast.temporary())?);
        let scope =
            ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), &target);
        for (index, syntax) in pending {
            let name = ColumnName::from(syntax.name().as_str());
            ColumnDefinition::resolve_constraints_in(
                syntax,
                context,
                &self.name,
                &name,
                &mut self.columns.0[*index],
                Some(&scope),
            )?;
        }
        // Forward references can only be validated once every constraint is present.
        for (index, _) in pending {
            let column = &self.columns.0[*index];
            if let Some(generated) = column.generated_constraint()
                && !generated.validate_references(&self.columns, context)?
            {
                self.columns.0[*index].reject_declaration();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod generated_column_tests {
    use crate::{
        context::TableInfoRead,
        names::{ColumnName, FullName},
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn binds_stored_expression_to_declared_table() -> testresult::TestResult {
        let pair = apply_ownership_sql(
            ownership_context(),
            "CREATE TABLE t(g integer GENERATED ALWAYS AS (id) STORED, id integer)",
        )?;
        let table = pair
            .context()
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap();
        let column = table.get_column_def(&ColumnName::from("g")).unwrap();
        assert!(column.has_stored_generation());
        let reference = column
            .generated_constraint()
            .unwrap()
            .expression()
            .table_column_reference()
            .unwrap();
        assert_eq!(reference.table_id(), table.id());
        assert_eq!(reference.bound_column(), Some(&ColumnName::from("id")));
        Ok(())
    }

    #[test]
    fn rejected_generation_does_not_publish_table() -> testresult::TestResult {
        let pair = apply_ownership_sql(
            ownership_context(),
            "CREATE TABLE t(g integer GENERATED ALWAYS AS (g) STORED)",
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
                .get_table_impl(&FullName::with_schema("public", "t"))
                .is_none()
        );
        Ok(())
    }
}

impl CreateTable {
    fn declare_table(
        ast: &AstTable,
        context: &mut impl ParseContext,
        source: &SourcePathWithSpan,
        name: &TableName,
    ) -> Result<Self, AnalysisError> {
        let column_owner = if context.dialect() == AstDialect::sqlite() {
            TableName::from(context.creation_name(name.full_name(), ast.temporary())?)
        } else {
            name.clone()
        };
        let mut columns = Vec::new();
        let mut pending = Vec::new();
        let mut sequences = GeneratedSequences::default();
        for column in ast.columns() {
            LocalName::from(column.name().as_str()).lint_identifier_length(context)?;
            if ast.is_partition() || ast.extras().of_type().is_some() {
                continue;
            }
            let (definition, deferred) =
                Self::declare_column(ast, column, context, name, &column_owner, &mut sequences)?;
            if let Some(declaration) = deferred {
                pending.push((columns.len(), declaration));
            }
            columns.push(definition);
        }
        let mut table = Self::new(name, columns, ast.mode(), ast.temporary(), source);
        table.resolve_relation(ast, context)?;
        if !table.declarations_can_apply() && table.relation.is_some() {
            return Ok(table);
        }
        for (index, syntax) in &mut pending {
            if let Some(position) =
                table.columns.0.iter().position(|c| {
                    c.name().as_ref() == Some(&ColumnName::from(syntax.name().as_str()))
                })
            {
                *index = position;
            }
        }
        table.resolve_generated_columns(ast, context, &pending)?;
        table.partitioned = ast.is_partitioned();
        table.partition = ast.is_partition();
        table.retain_generated_sequences(sequences.into_sequences_at(source, table.id()));
        Ok(table)
    }

    fn declare_column(
        ast: &AstTable,
        column: &AstColumn,
        context: &mut impl ParseContext,
        name: &TableName,
        column_owner: &TableName,
        sequences: &mut GeneratedSequences,
    ) -> Result<(ColumnDefinition, Option<AstColumn>), AnalysisError> {
        let declaration = if context.dialect() == AstDialect::postgres() {
            column.without_foreign_keys()
        } else {
            column.clone()
        };
        let defer = context.dialect() == AstDialect::postgres()
            && declaration
                .constraints()
                .iter()
                .any(|c| matches!(c.constraint(), AstColumnConstraint::Generated(..)))
            && GeneratedSequences::integer_for_ast_column(&declaration, context).is_none();
        let mut definition = if defer {
            ColumnDefinition::declare(&declaration, context, name)?
        } else {
            ColumnDefinition::from_ast_serial(
                &declaration,
                context,
                column_owner,
                ast.temporary(),
                sequences,
            )?
        };
        if context.dialect() == AstDialect::postgres()
            && !sequences.stage_identity(context, name, ast.temporary(), &declaration)?
        {
            definition.reject_declaration();
        }
        let deferred = if defer { Some(declaration) } else { None };
        Ok((definition, deferred))
    }

    #[cfg(test)]
    pub(crate) fn from_ast_inner(
        ast: &AstTable,
        context: &mut impl ParseContext,
        source: &SourcePathWithSpan,
        names: &mut ConstraintNames,
    ) -> Result<Self, AnalysisError> {
        let name = TableName::from(FullName::from_ast_name(ast.name())?);
        Self::from_resolved_target(ast, context, source, names, &name)
    }

    fn from_resolved_target(
        ast: &AstTable,
        context: &mut impl ParseContext,
        source: &SourcePathWithSpan,
        names: &mut ConstraintNames,
        name: &TableName,
    ) -> Result<Self, AnalysisError> {
        if ast.query().is_some() {
            todo!()
        }
        name.full_name().name().lint_identifier_length(context)?;
        let mut table = Self::declare_table(ast, context, source, name)?;
        if let Some(relation) = &table.relation
            && !relation.valid()
        {
            return Ok(table);
        }
        for check in table.checks() {
            names.reserve(check.name());
        }
        table.resolve_declared_keys(ast, context)?;
        table.inherit_partition_keys(context, names)?;
        Self::resolve_ast_foreign_keys(ast, context, &mut table)?;
        if context.dialect() == AstDialect::postgres() {
            table.resolve_postgres_foreign_key_indexes(ast, context)?;
            table.validate_explicit_nullability(ast, context)?;
            table.apply_primary_key_nullability();
        } else if context.dialect() == AstDialect::sqlite() {
            table.retain_sqlite_inline_foreign_keys();
        }
        Self::resolve_ast_inline_checks(ast, context, &mut table, names)?;
        Self::resolve_ast_checks(ast, context, &mut table, names)?;
        table.validate_partition_constraints(context)?;
        table.validate_generated_sequences(context)?;
        table.bind_tablespace(context)?;
        Ok(table)
    }
}

impl CreateTable {
    fn validate_explicit_nullability(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let primary_keys: Vec<_> = self.primary_key_columns().into_iter().cloned().collect();
        let rejects_inline_key = context.postgres_version().is_some_and(|v| v.major() >= 18);
        for declaration in ast.columns() {
            let name = ColumnName::from(declaration.name().as_str());
            let nullable = declaration
                .constraints()
                .iter()
                .any(|c| matches!(c.constraint(), AstColumnConstraint::Nullability(false, ..)));
            if !nullable {
                continue;
            }
            let not_null = declaration
                .constraints()
                .iter()
                .any(|c| matches!(c.constraint(), AstColumnConstraint::Nullability(true, ..)));
            let inline_key = declaration
                .constraints()
                .iter()
                .any(|c| matches!(c.constraint(), AstColumnConstraint::PrimaryKey(..)));
            if not_null || (inline_key && rejects_inline_key) {
                if let Some(column) = self.columns.get_column_mut(&name) {
                    column.reject_nullability();
                }
                context.report_problem(AnalysisProblem::ColumnNullabilityConflict(
                    self.name().into(),
                    (&name).into(),
                ))?;
            } else if inline_key || primary_keys.contains(&name) {
                context.report_problem(AnalysisProblem::PrimaryKeyOverridesNull(
                    self.name().into(),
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
        context::BaseParseContext,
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
                .has_nullability_conflict(),
            !applicable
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
        use crate::context::SequenceInfoRead;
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
                .get_table(&TableName::from(FullName::with_schema("public", "t")))
                .is_none()
        );
        assert!(
            pair.context()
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
                .get_table(&TableName::from(FullName::with_schema("public", "t")))
                .is_none()
        );
        Ok(())
    }
}

impl CreateTable {
    fn resolve_declared_keys(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let postgres = context.dialect() == AstDialect::postgres();
        self.resolve_declared_not_null(ast, context)?;
        let mut effective: Vec<(DeclaredKey<'_>, Constraint)> = Vec::new();
        for declaration in DeclaredKey::ordered(ast, postgres) {
            let key = declaration.resolve(self, context)?;
            if postgres
                && let Some((_, prior)) = effective.iter_mut().find(|(candidate, prior)| {
                    candidate.matches(&declaration)
                        && prior.unique_key_columns() == key.unique_key_columns()
                })
            {
                if prior.name().is_empty() && !key.name().is_empty() {
                    prior.rename_index_backed_constraint(key.name());
                }
                if key.is_inline_key() {
                    prior.mark_inline_key();
                }
            } else {
                effective.push((declaration, key));
            }
        }
        self.resolve_declared_exclusions(ast, context)?;
        for (_, key) in effective {
            self.record_declared_constraint(&key)?;
        }
        Ok(())
    }

    fn resolve_declared_not_null(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        for definition in ast.constraints() {
            if let Some(name) = definition.name() {
                LocalName::from(name.as_str()).lint_identifier_length(context)?;
            }
            if let Some(mut constraint) = Constraint::from_ast_not_null(
                definition,
                context,
                self.name(),
                Some(self.declared_columns()),
            )? {
                if let Constraint::NotNull(value, _) = &mut constraint {
                    value.mark_validated();
                }
                self.apply_not_null_constraint(&constraint);
                self.record_declared_constraint(&constraint)?;
            }
        }
        Ok(())
    }

    fn resolve_declared_exclusions(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        for definition in ast.constraints() {
            if matches!(definition.constraint(), AstColumnConstraint::Exclusion) {
                let scope = ScalarAnalysisContext::declared_table(
                    self.declared_columns(),
                    self.id(),
                    self.name(),
                );
                let exclusion = ExclusionConstraint::analyze(
                    definition,
                    context,
                    self.name(),
                    &scope,
                    Some(self),
                )?;
                self.record_declared_constraint(&Constraint::Exclusion(Box::new(exclusion)))?;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[cfg(test)]
mod test_preserves_explicit_creation_mode {
    use crate::{
        ast::CreateTableMode,
        names::SchemaName,
        sem::{SourcePathWithSpan, create_table::CreateTable},
        test_helpers::{
            TestParseContext, parse_create_table, sem_builder, source_span, test_context,
        },
    };

    #[rstest::rstest]
    #[case(CreateTableMode::Default)]
    #[case(CreateTableMode::IfNotExists)]
    #[case(CreateTableMode::OrReplace)]
    fn preserves_explicit_creation_mode(
        mut test_context: TestParseContext,
        source_span: SourcePathWithSpan,
        #[case] mode: CreateTableMode,
    ) -> testresult::TestResult {
        test_context.set_get_search_path_result(&[
            SchemaName::from("public"),
            SchemaName::from("pg_catalog"),
        ]);
        let syntax = parse_create_table("create table users(id integer)").named(
            sem_builder().table_name("users").full_name(),
            mode,
            true,
        );
        let table = CreateTable::from_ast(&syntax, &mut test_context, &source_span)?;
        assert_eq!(table.mode(), &mode);
        assert!(table.temporary());
        Ok(())
    }
}

impl CreateTable {
    fn retain_sqlite_inline_foreign_keys(&mut self) {
        let keys = self
            .columns
            .0
            .iter_mut()
            .flat_map(ColumnDefinition::inline_foreign_keys_mut);
        for (slot, key) in keys.enumerate() {
            key.retain_sqlite_binding(slot);
        }
    }

    fn resolve_postgres_foreign_key_indexes(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self.foreign_keys().next().is_none() && InlineForeignKey::iter(ast).next().is_none() {
            return Ok(());
        }
        let identity = context.creation_name(self.name().full_name(), self.temporary())?;
        let indexes = self.declared_indexes(&identity)?;
        let primary_key = self.retained_primary_key_identity().map(str::to_owned);
        let scope =
            ForeignKeyIndexScope::new(&identity, Some(self.id()), primary_key.as_deref(), &indexes);
        for constraint in self.constraints.values_mut() {
            if let Constraint::Foreign(key) = constraint {
                key.resolve_supporting_index(context, &scope)?;
            }
        }

        self.resolve_postgres_inline_foreign_keys(ast, context, &scope)
    }

    fn referenced_column_type(
        &self,
        context: &impl ParseContext,
        target: &ForeignKeyTarget,
        column: Option<&ColumnName>,
    ) -> Option<TypeReference> {
        let id = target.id()?;
        let column = column?;
        let definition = if id == self.id() {
            self.get_column_def(column)
        } else {
            context.get_table_by_id(id)?.1.get_column_def(column)
        };
        definition?.get_type_cloned()
    }

    fn resolve_postgres_inline_foreign_keys(
        &mut self,
        ast: &AstTable,
        context: &mut impl ParseContext,
        scope: &ForeignKeyIndexScope<'_>,
    ) -> Result<(), AnalysisError> {
        for (slot, inline) in InlineForeignKey::iter(ast).enumerate() {
            let name = ColumnName::from(inline.column);
            let reference = inline.reference;
            let requested = TableName::from(FullName::from_ast_name(reference.table())?);
            let explicit = Constraint::referenced_columns_from_ast(reference);
            if explicit.as_ref().is_some_and(|columns| columns.len() != 1) {
                return AnalysisError::raise_unexpected_input(
                    "foreign key target column count != 1",
                );
            }
            let (target, columns, _) = ForeignKeyTarget::resolve_declared_reference(
                context,
                &requested,
                explicit.as_deref(),
                self,
                true,
            )?;
            let referenced_column = match columns.as_deref() {
                Some([column]) => Some(column),
                Some(columns) if !columns.is_empty() => {
                    context.report_analysis_problem(
                        AnalysisProblem::inline_foreign_key_target_arity(&requested),
                    )?;
                    None
                }
                _ => None,
            };
            let target_type = self.referenced_column_type(context, &target, referenced_column);
            let mut key = ForeignKeyColumnConstraint::with_target(
                self.name(),
                &name,
                target,
                referenced_column,
                target_type.as_ref(),
                reference.match_type().as_ref(),
                reference.delete_action().clone(),
                reference.update_action().clone(),
                reference.deferrability().clone(),
                reference.validity().clone(),
            );
            key.retain_name(inline.constraint.name().as_deref());
            key.retain_postgres_deferrability(inline.following);
            key.retain_catalog_binding(slot, explicit.is_none());
            key.resolve_supporting_index(context, scope)?;

            if let Some(declaration) = self.get_column_def(&name)
                && let Some(source) = declaration.get_type()
                && let Some(target_type) = &target_type
                && let Some(target) = key.primary_key_table(context)
                && let Some(referenced_column) = referenced_column
                && source != target_type
            {
                context.report_analysis_problem(
                    AnalysisProblem::foreign_key_column_type_mismatch(
                        self.name(),
                        &name,
                        source,
                        &target,
                        referenced_column,
                        target_type,
                    ),
                )?;
            }
            if let Some(declaration) = self.columns.get_column_mut(&name) {
                declaration.push_constraint(ColumnConstraint::foreign_key(key));
            }
        }
        Ok(())
    }

    pub(crate) fn resolve_ast_foreign_keys(
        ast: &AstTable,
        context: &mut impl ParseContext,
        table: &mut Self,
    ) -> Result<(), AnalysisError> {
        for definition in ast.constraints() {
            if let Some(constraint) =
                Constraint::from_ast_declared_foreign_key(definition, context, table)?
            {
                table.record_declared_constraint(&constraint)?;
            }
        }
        Ok(())
    }
}

impl CreateTable {
    pub(crate) fn resolve_ast_inline_checks(
        ast: &AstTable,
        context: &mut impl ParseContext,
        table: &mut Self,
        names: &mut ConstraintNames,
    ) -> Result<(), AnalysisError> {
        if !ast
            .columns()
            .iter()
            .any(CheckColumnConstraint::has_ast_column_checks)
        {
            return Ok(());
        }
        let target =
            TableName::from(context.creation_name(table.name().full_name(), ast.temporary())?);
        for syntax in ast.columns() {
            if !CheckColumnConstraint::has_ast_column_checks(syntax) {
                continue;
            }
            let name = ColumnName::from(syntax.name().as_str());
            let mut column = table
                .get_column_def(&name)
                .expect("declared column")
                .clone();
            ColumnDefinition::resolve_ast_inline_checks(
                syntax,
                context,
                &target,
                Some((table.declared_columns(), table.id())),
                names,
                &mut column,
            )?;
            table.replace_declared_column(&column);
        }
        Ok(())
    }

    pub(crate) fn resolve_ast_checks(
        ast: &AstTable,
        context: &mut impl ParseContext,
        table: &mut Self,
        names: &mut ConstraintNames,
    ) -> Result<(), AnalysisError> {
        if !ast.constraints().iter().any(AstTableConstraint::is_check) {
            return Ok(());
        }
        let target = context.creation_name(table.name().full_name(), ast.temporary())?;
        for definition in ast.constraints() {
            if definition.is_check() {
                let scope = ScalarAnalysisContext::declared_table(
                    table.declared_columns(),
                    table.id(),
                    &TableName::from(target.clone()),
                );
                let mut check =
                    CheckConstraint::from_ast_expression(definition, context, &scope, false)?;
                if table
                    .checks()
                    .any(|prior| prior.same_inherited_check(&check))
                    && !ast.extras().inherits().is_empty()
                {
                    continue;
                }
                if !names.reserve(check.name()) {
                    check.reject_duplicate_name(context)?;
                }
                table.record_declared_constraint(&Constraint::Check(check))?;
            }
        }
        Ok(())
    }
}

impl DropTable {
    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstDropTable,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        if context.dialect() == AstDialect::postgres() {
            let statement = Self::analyze_postgres(ast, &mut context)?;
            let context = context.apply_drop_table(&statement)?;
            return Ok(AstAndContextPair::new(
                SemAst::from_drop_table(&statement),
                context,
            ));
        }
        let mut names = Vec::new();
        for name in ast.names() {
            let table_name = TableName::from(FullName::from_ast_name(name)?);
            if !ast.if_exists() && context.get_table(&table_name).is_none() {
                context.report_analysis_problem(AnalysisProblem::table_not_found(&table_name))?;
            }
            names.push(table_name);
        }
        let drop_table = Self::new(&names, ast.if_exists(), ast.cascade());
        context = context.apply_drop_table(&drop_table)?;
        Ok(AstAndContextPair::new(
            SemAst::from_drop_table(&drop_table),
            context,
        ))
    }
}

#[cfg(test)]
mod test_analyze_drop_stmt {
    use crate::{
        ast::{Dialect, StatementNode},
        parse_statements,
        sem::DropTable,
        test_helpers::{TestParseContext, test_context},
    };

    use ::testresult::TestResult;

    #[rstest::rstest]
    #[case("drop table table_one", false, false)]
    #[case("drop table if exists table_one", true, false)]
    #[case("drop table table_one cascade", false, true)]
    #[case("drop table table_one restrict", false, false)]
    fn test_analyze_drop_stmt(
        test_context: TestParseContext,
        #[case] sql: &str,
        #[case] if_exists: bool,
        #[case] cascade: bool,
    ) -> TestResult {
        let statement = parse_statements(sql, Dialect::postgres())
            .next()
            .expect("statement")?
            .into_test_node();
        let StatementNode::DropTable(node) = statement else {
            panic!("expect DropTable")
        };
        let (ast, _result_context) =
            DropTable::from_ast_and_apply(&node, test_context)?.into_parts();
        let Some(drop_table) = ast.as_drop_table() else {
            panic!("{ast:?} is not DropTable");
        };
        assert_eq!(drop_table.if_exists(), if_exists);
        assert_eq!(drop_table.cascade(), cascade);
        let table_name = drop_table.table_names.first().unwrap();
        table_name.assert_table_name("table_one");

        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[cfg(test)]
mod test_analyze_drop_table {
    use crate::{
        ast::{Dialect, StatementNode},
        parse_statements,
        sem::create_table::DropTable,
        test_helpers::{TestParseContext, test_context},
    };

    use ::testresult::TestResult;

    #[rstest::rstest]
    fn test_analyze_drop_table(test_context: TestParseContext) -> TestResult {
        let statement = parse_statements("drop table if exists table_one", Dialect::sqlite())
            .next()
            .expect("statement")?
            .into_test_node();
        let StatementNode::DropTable(node) = statement else {
            panic!("expect DropTable")
        };
        let (ast, result_context) =
            DropTable::from_ast_and_apply(&node, test_context.with_dialect(Dialect::sqlite()))?
                .into_parts();
        let Some(drop_table) = ast.as_drop_table() else {
            panic!("{ast:?} is not DropTable")
        };
        assert!(drop_table.if_exists());
        let table_name = drop_table.table_names().first().unwrap();
        table_name.assert_table_name("table_one");
        assert_eq!(result_context.reported_problem_count(), 0);

        Ok(())
    }
}
