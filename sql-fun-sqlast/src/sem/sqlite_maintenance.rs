//! SQLite maintenance operations and their statically resolved operands.

use crate::{
    CacheContext,
    ast::{Expr, Name, Vacuum},
    context::ParseContext,
    error::AnalysisError,
    names::{FullName, SchemaName, ViewName},
    sem::{
        AnalysisProblem, PgBuiltInType, ScalarAnalysisContext, SemAst, SemScalarExpr,
        parameter_resolution::ParameterResolution, search_path::expand_relation_search_path,
        traversal::SemanticVisitor,
    },
};

/// Target of a SQLite statistics refresh.
#[derive(Clone, Debug)]
pub enum AnalyzeTarget {
    /// All databases covered by bare ANALYZE, excluding temp.
    All,
    /// One database.
    Database(SchemaName),
    /// A table.
    Table(FullName),
    /// An index.
    Index(FullName),
    /// Reload stored statistics for a database through its schema table.
    SchemaTable(SchemaName),
    /// A view, which SQLite accepts without gathering statistics.
    View(FullName),
    /// A rejected target, preserving its written name and diagnostic.
    Rejected(Box<RejectedMaintenance>),
}

/// Statically analyzed SQLite maintenance operation.
#[derive(Clone, Debug)]
pub enum SqliteMaintenance {
    /// Refresh planner statistics.
    Analyze(AnalyzeTarget),
    /// Rebuild indexes matching the recorded scope.
    Reindex(IndexMaintenanceTarget),
    /// Optimize eligible Turso indexes.
    OptimizeIndex(IndexMaintenanceTarget),
    /// Rebuild or copy a database.
    Vacuum(VacuumOperation),
}

/// A completed maintenance target lookup or an engine-wide scope.
#[derive(Clone, Debug)]
pub enum IndexMaintenanceTarget {
    /// All indexes eligible for the operation.
    All,
    /// The effects selected by a named REINDEX.
    Rebuild(ReindexSelection),
    /// A Turso index, including the valid no-op case.
    Optimize(OptimizeIndexSelection),
    /// A rejected operation.
    Rejected(Box<RejectedMaintenance>),
}

/// A named index selected by Turso OPTIMIZE INDEX.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct OptimizeIndexSelection {
    /// Canonical index identity.
    index: FullName,
    /// Whether the index method supports optimization.
    eligible: bool,
}

/// The union of index scopes selected by a named REINDEX.
#[derive(Clone, Debug, Default, derive_getters::Getters)]
pub struct ReindexSelection {
    /// Rebuild all expression indexes.
    expressions: bool,
    /// Rebuild indexes using this collation.
    collation: Option<FullName>,
    /// Rebuild indexes belonging to this resolved relation.
    relation: Option<FullName>,
    /// Rebuild this resolved index.
    index: Option<FullName>,
}

impl IndexMaintenanceTarget {
    fn resolve(
        name: &Name,
        optimize: bool,
        turso: bool,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let requested = match name.parts() {
            [local] => FullName::from_local_name(local),
            [database, local] => {
                let Some(database) = context.sqlite_database(database) else {
                    let problem = AnalysisProblem::sqlite_maintenance_database_missing(database);
                    return RejectedMaintenance::report(name, problem, context).map(Self::Rejected);
                };
                FullName::with_schema(database.as_str(), local)
            }
            _ => {
                return Err(AnalysisError::unexpected_input_error(
                    "index maintenance target",
                ));
            }
        };
        if optimize {
            if let Some(index) = context.sqlite_maintenance_index(&requested) {
                return Ok(Self::Optimize(OptimizeIndexSelection {
                    eligible: context.turso_index_can_optimize(&index),
                    index,
                }));
            }
            let problem = AnalysisProblem::TursoOptimizeIndexMissing((&requested).into());
            return RejectedMaintenance::report(name, problem, context).map(Self::Rejected);
        }
        let selection = ReindexSelection::resolve(&requested, turso, context);
        if selection.expressions
            || selection.collation.is_some()
            || selection.relation.is_some()
            || selection.index.is_some()
        {
            return Ok(Self::Rebuild(selection));
        }
        let problem = AnalysisProblem::SqliteReindexTargetMissing((&requested).into());
        RejectedMaintenance::report(name, problem, context).map(Self::Rejected)
    }
}

impl ReindexSelection {
    fn resolve(name: &FullName, turso: bool, context: &impl ParseContext) -> Self {
        let unqualified = name.schema().is_none();
        let expressions =
            !turso && unqualified && name.name().as_str().eq_ignore_ascii_case("expressions");
        let (collation, collation_first) = if !unqualified {
            (None, false)
        } else if turso {
            match context.turso_reindex_collation(name) {
                Some((collation, first)) => (Some(collation), first),
                None => (None, false),
            }
        } else {
            (context.sqlite_reindex_collation(name), true)
        };
        if collation_first && collation.is_some() {
            return Self {
                expressions,
                collation,
                ..Self::default()
            };
        }
        let relation =
            expand_relation_search_path(context, name, |key| context.sqlite_relation_identity(key));
        let index = if turso && relation.is_some() {
            None
        } else {
            context.sqlite_maintenance_index(name)
        };
        let collation = collation.filter(|_| relation.is_none() && index.is_none());
        Self {
            expressions,
            collation,
            relation,
            index,
        }
    }
}

/// The operand and reason retained when a maintenance name cannot be resolved.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct RejectedMaintenance {
    /// Written name components, including the database qualifier when present.
    name: Vec<String>,
    /// Reason the operation was rejected.
    problem: AnalysisProblem,
}

impl RejectedMaintenance {
    fn report(
        name: &Name,
        problem: AnalysisProblem,
        context: &mut impl ParseContext,
    ) -> Result<Box<Self>, AnalysisError> {
        context.report_analysis_problem(problem.clone())?;
        Ok(Box::new(Self {
            name: name.parts().to_vec(),
            problem,
        }))
    }
}

/// Bound SQLite database rebuild or copy.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct VacuumOperation {
    /// Resolved source database or the retained lookup rejection.
    database: Result<SchemaName, Box<RejectedMaintenance>>,
    /// Destination expression for VACUUM INTO.
    destination: Option<Box<SemScalarExpr>>,
    /// Whether the destination passed the static filename type check.
    destination_valid: bool,
}

impl AnalyzeTarget {
    fn resolve(name: &Name, context: &mut impl ParseContext) -> Result<Self, AnalysisError> {
        let ([local] | [_, local]) = name.parts() else {
            return Err(AnalysisError::unexpected_input_error("ANALYZE target"));
        };
        let requested = if let [database, _] = name.parts() {
            let Some(resolved) = context.sqlite_database(database) else {
                let problem = AnalysisProblem::sqlite_maintenance_database_missing(database);
                return RejectedMaintenance::report(name, problem, context).map(Self::Rejected);
            };
            FullName::with_schema(resolved.as_str(), local)
        } else {
            if let Some(database) = context.sqlite_database(local) {
                return Ok(Self::Database(database));
            }
            FullName::from_local_name(local)
        };
        if let Some(database) = Self::schema_table_database(&requested) {
            return Ok(Self::SchemaTable(database));
        }
        if let Some(index) = context.sqlite_maintenance_index(&requested) {
            return Ok(Self::Index(index));
        }
        if let Some(relation) = expand_relation_search_path(context, &requested, |key| {
            context.sqlite_relation_identity(key)
        }) {
            return Ok(
                if context
                    .get_view(&ViewName::from_full_name(&relation))
                    .is_some()
                {
                    Self::View(relation)
                } else {
                    Self::Table(relation)
                },
            );
        }
        let problem = AnalysisProblem::sqlite_analyze_target_missing(&requested);
        RejectedMaintenance::report(name, problem, context).map(Self::Rejected)
    }

    fn schema_table_database(name: &FullName) -> Option<SchemaName> {
        let local = name.name().as_str();
        let database = name.schema();
        if ["sqlite_schema", "sqlite_master"]
            .into_iter()
            .any(|alias| local.eq_ignore_ascii_case(alias))
        {
            return Some(
                database
                    .cloned()
                    .unwrap_or_else(|| SchemaName::from("main")),
            );
        }
        if ["sqlite_temp_schema", "sqlite_temp_master"]
            .into_iter()
            .any(|alias| local.eq_ignore_ascii_case(alias))
            && database.is_none_or(|database| database.as_str().eq_ignore_ascii_case("temp"))
        {
            return Some(SchemaName::from("temp"));
        }
        None
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod target_tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        context::ParseContext,
        names::{FullName, SchemaName, TableName},
        sem::{AnalyzeTarget, CreateIndex, IndexElementCollection, SemAst, SqliteMaintenance},
        test_helpers::{TestParseContext, public_analysis::statement},
    };

    #[test]
    fn resolves_database_and_index_names_from_the_selected_catalog() -> testresult::TestResult {
        let mut context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let database = SchemaName::from("Aux");
        context.setup_sqlite_attachment(database.clone());
        context.set_search_path(&[SchemaName::from("main"), database.clone()]);
        let name = FullName::with_schema("Aux", "Names");
        let index = CreateIndex::new(
            &name,
            &TableName::from(FullName::with_schema("Aux", "t")),
            &IndexElementCollection::default(),
        );
        context = context.apply_create_index(&index)?;
        let mut cache = CacheContext::new();

        let result = SemAst::from_ast(
            &statement("ANALYZE aux", Dialect::sqlite()),
            context,
            &mut cache,
        )?;
        assert!(matches!(result.ast(), SemAst::SqliteMaintenance(value)
            if matches!(value.as_ref(), SqliteMaintenance::Analyze(AnalyzeTarget::Database(found))
                if found == &database)));

        let result = SemAst::from_ast(
            &statement("ANALYZE AUX.names", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(matches!(result.ast(), SemAst::SqliteMaintenance(value)
            if matches!(value.as_ref(), SqliteMaintenance::Analyze(AnalyzeTarget::Index(found))
                if found == &name)));
        Ok(())
    }

    #[rstest::rstest]
    #[case::missing_target("ANALYZE missing", "sqlite_analyze_target_missing")]
    #[case::unknown_database("ANALYZE missing.t", "sqlite_maintenance_database_missing")]
    fn retains_a_rejected_target(#[case] sql: &str, #[case] code: &str) -> testresult::TestResult {
        let context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let mut cache = CacheContext::new();
        let result = SemAst::from_ast(&statement(sql, Dialect::sqlite()), context, &mut cache)?;
        assert!(result.context().has_reported_problem(code));
        assert!(matches!(result.ast(), SemAst::SqliteMaintenance(operation)
            if matches!(operation.as_ref(), SqliteMaintenance::Analyze(AnalyzeTarget::Rejected(rejection))
                if rejection.problem().code() == code)));
        let next = SemAst::from_ast(
            &statement("SELECT 1", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(next.ast().result_columns().is_some());
        Ok(())
    }
}

impl SemAst {
    fn sqlite_maintenance(operation: SqliteMaintenance) -> Self {
        Self::SqliteMaintenance(Box::new(operation))
    }
}

impl SqliteMaintenance {
    pub(crate) fn visit_references(
        &self,
        visitor: &mut impl SemanticVisitor,
    ) -> Result<(), AnalysisError> {
        if let Self::Vacuum(operation) = self
            && let Some(destination) = operation.destination()
        {
            destination.visit(visitor)?;
        }
        Ok(())
    }
}

impl SqliteMaintenance {
    pub(crate) fn index_maintenance(
        target: Option<&Name>,
        optimize: bool,
        context: &mut impl ParseContext,
    ) -> Result<SemAst, AnalysisError> {
        let turso = context
            .metadata()
            .engine()
            .as_custom()
            .is_some_and(|engine| engine.eq_ignore_ascii_case("turso"));
        let target = if optimize && !turso {
            let name = target.cloned().unwrap_or_default();
            IndexMaintenanceTarget::Rejected(RejectedMaintenance::report(
                &name,
                AnalysisProblem::TursoOptimizeIndexRequired,
                context,
            )?)
        } else {
            target
                .map(|name| IndexMaintenanceTarget::resolve(name, optimize, turso, context))
                .transpose()?
                .unwrap_or(IndexMaintenanceTarget::All)
        };
        let operation = if optimize {
            Self::OptimizeIndex(target)
        } else {
            Self::Reindex(target)
        };
        Ok(SemAst::sqlite_maintenance(operation))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod index_maintenance_tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        context::ParseContext,
        names::{FullName, SchemaName, TableName},
        sem::{
            CreateIndex, IndexElementCollection, IndexMaintenanceTarget, SemAst, SqliteMaintenance,
        },
        test_helpers::{TestParseContext, public_analysis::statement},
    };

    #[rstest::rstest]
    #[case::keyword("REINDEX EXPRESSIONS", true)]
    #[case::quoted("REINDEX \"ExPrEsSiOnS\"", true)]
    #[case::qualified("REINDEX main.expressions", false)]
    fn expression_scope_and_named_index(
        #[case] sql: &str,
        #[case] expressions: bool,
    ) -> testresult::TestResult {
        let oracle = rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch(
            "CREATE TABLE t (a INTEGER); CREATE INDEX expressions ON t(a); \
             CREATE INDEX expression_index ON t(a + 1);",
        )?;
        oracle.execute_batch(sql)?;

        let index = FullName::with_schema("main", "expressions");
        let mut context = TestParseContext::default().with_dialect(Dialect::sqlite());
        context.set_search_path(&[SchemaName::from("main")]);
        let context = context.apply_create_index(&CreateIndex::new(
            &index,
            &TableName::from(FullName::with_schema("main", "t")),
            &IndexElementCollection::default(),
        ))?;
        let result = SemAst::from_ast(
            &statement(sql, Dialect::sqlite()),
            context,
            &mut CacheContext::new(),
        )?;
        let SemAst::SqliteMaintenance(operation) = result.ast() else {
            panic!("expected index maintenance");
        };
        let SqliteMaintenance::Reindex(IndexMaintenanceTarget::Rebuild(selection)) =
            operation.as_ref()
        else {
            panic!("expected a resolved REINDEX scope");
        };
        assert_eq!(*selection.expressions(), expressions);
        assert_eq!(selection.index().as_ref(), Some(&index));
        assert!(result.ast().result_columns().is_none());
        assert_eq!(result.context().create_indexes_len(), 1);
        Ok(())
    }

    #[rstest::rstest]
    #[case::reindex("REINDEX missing", "sqlite_reindex_target_missing")]
    #[case::optimize("OPTIMIZE INDEX", "turso_optimize_index_required")]
    fn reports_rejection_and_continues(
        #[case] sql: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let oracle = rusqlite::Connection::open_in_memory()?;
        assert!(oracle.execute_batch(sql).is_err());
        let mut cache = CacheContext::new();
        let result = SemAst::from_ast(
            &statement(sql, Dialect::sqlite()),
            TestParseContext::default().with_dialect(Dialect::sqlite()),
            &mut cache,
        )?;
        assert!(result.context().has_reported_problem(diagnostic));
        let SemAst::SqliteMaintenance(operation) = result.ast() else {
            panic!("expected index maintenance");
        };
        let (SqliteMaintenance::Reindex(IndexMaintenanceTarget::Rejected(rejection))
        | SqliteMaintenance::OptimizeIndex(IndexMaintenanceTarget::Rejected(rejection))) =
            operation.as_ref()
        else {
            panic!("expected a retained rejection");
        };
        assert_eq!(rejection.problem().code(), diagnostic);
        let next = SemAst::from_ast(
            &statement("SELECT 1", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(next.ast().result_columns().is_some());
        Ok(())
    }

    #[rstest::rstest]
    #[case::ordinary_index(false)]
    #[case::index_method(true)]
    fn turso_retains_all_scope_and_named_index_eligibility(
        #[case] eligible: bool,
    ) -> testresult::TestResult {
        let metadata = serde_json::from_value(serde_json::json!({
            "engine": "Turso", "dialect": "SQLite"
        }))?;
        let index = FullName::with_schema("main", "idx");
        let mut context = TestParseContext::default().with_metadata(&metadata);
        if eligible {
            context.setup_turso_optimizable_index(&index);
        }
        let context = context.apply_create_index(&CreateIndex::new(
            &index,
            &TableName::from(FullName::with_schema("main", "t")),
            &IndexElementCollection::default(),
        ))?;
        let mut cache = CacheContext::new();
        let all = SemAst::from_ast(
            &statement("OPTIMIZE INDEX", Dialect::sqlite()),
            context,
            &mut cache,
        )?;
        assert!(matches!(all.ast(), SemAst::SqliteMaintenance(operation)
            if matches!(operation.as_ref(), SqliteMaintenance::OptimizeIndex(IndexMaintenanceTarget::All))));
        let named = SemAst::from_ast(
            &statement("OPTIMIZE INDEX main.idx", Dialect::sqlite()),
            all.into_context(),
            &mut cache,
        )?;
        assert!(matches!(named.ast(), SemAst::SqliteMaintenance(operation)
            if matches!(operation.as_ref(), SqliteMaintenance::OptimizeIndex(
                IndexMaintenanceTarget::Optimize(selection))
                if selection.index() == &index && *selection.eligible() == eligible)));
        Ok(())
    }
}

impl SqliteMaintenance {
    pub(crate) fn analyze_statistics(
        target: Option<&Name>,
        context: &mut impl ParseContext,
    ) -> Result<SemAst, AnalysisError> {
        let target = target
            .map(|name| AnalyzeTarget::resolve(name, context))
            .transpose()?
            .unwrap_or(AnalyzeTarget::All);
        Ok(SemAst::sqlite_maintenance(Self::Analyze(target)))
    }

    pub(crate) fn vacuum(
        statement: &Vacuum,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
    ) -> Result<SemAst, AnalysisError> {
        let database = if let Some(name) = statement.database()
            && let Some(database) = name.parts().first()
        {
            if let Some(resolved) = context.sqlite_database(database) {
                Ok(resolved)
            } else {
                let problem = AnalysisProblem::sqlite_maintenance_database_missing(database);
                Err(RejectedMaintenance::report(name, problem, context)?)
            }
        } else {
            Ok(SchemaName::from("main"))
        };
        let destination = statement
            .destination()
            .as_ref()
            .map(|expression| Self::analyze_destination(expression, context, cache).map(Box::new))
            .transpose()?;
        let destination_valid = destination.as_ref().is_none_or(|destination| {
            destination
                .as_const()
                .is_none_or(|value| value.as_string().is_some())
        });
        if !destination_valid {
            context
                .report_analysis_problem(AnalysisProblem::sqlite_vacuum_destination_not_text())?;
        }
        Ok(SemAst::sqlite_maintenance(Self::Vacuum(VacuumOperation {
            database,
            destination,
            destination_valid,
        })))
    }

    fn analyze_destination(
        expression: &Expr,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
    ) -> Result<SemScalarExpr, AnalysisError> {
        context.begin_parameter_type_analysis();
        let result = Self::analyze_destination_in(expression, context, cache);
        context.finish_analysis(result)
    }

    fn analyze_destination_in(
        expression: &Expr,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let mut destination = SemScalarExpr::from_ast_scalar_in(
            expression,
            context,
            &ScalarAnalysisContext::default(),
        )?;
        destination.complete_grouping(context)?;
        if context.parameter_inference_needed() {
            let constraints = ParameterResolution::infer_expression_result(
                &mut destination,
                context,
                cache,
                Some(&PgBuiltInType::text()),
            )?;
            context.set_parameter_constraints(&constraints);
        }
        Ok(destination)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        context::ParseContext,
        sem::{PgBuiltInType, SemAst, SqliteMaintenance},
        test_helpers::{TestParseContext, public_analysis::statement, schema_creation},
    };

    #[rstest::rstest]
    #[case::all("ANALYZE")]
    #[case::main("ANALYZE main")]
    #[case::qualified_table("ANALYZE main.t")]
    #[case::schema_table("ANALYZE main.sqlite_schema")]
    #[case::vacuum("VACUUM")]
    #[case::copy("VACUUM main INTO ':memory:'")]
    #[case::subquery("VACUUM INTO (SELECT ':memory:')")]
    fn maintenance_preserves_catalog_and_has_no_result_columns(
        #[case] sql: &str,
    ) -> testresult::TestResult {
        let context = schema_creation::apply_sqlite(
            schema_creation::sqlite_context(),
            "CREATE TABLE t (x INTEGER)",
        )?;
        let previous_problems = context.problems().len();
        let ast = statement(sql, Dialect::sqlite());
        let rendered = ast.deparse_sql(Dialect::sqlite())?;
        let mut cache = CacheContext::new();
        let result = SemAst::from_ast(&ast, context, &mut cache)?;

        assert!(matches!(result.ast(), SemAst::SqliteMaintenance(_)));
        assert!(result.ast().result_columns().is_none());
        assert_eq!(result.context().problems().len(), previous_problems);

        let after = SemAst::from_ast(
            &statement("SELECT x FROM t", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(after.ast().result_columns().is_some());
        let reparsed = statement(&rendered, Dialect::sqlite());
        assert_eq!(reparsed.kind(), ast.kind());
        Ok(())
    }

    #[test]
    fn vacuum_destination_constrains_its_parameter_to_text() -> testresult::TestResult {
        let ast = statement("VACUUM INTO ?1", Dialect::sqlite());
        let result = SemAst::from_ast(
            &ast,
            schema_creation::sqlite_context(),
            &mut CacheContext::new(),
        )?;
        let parameter = result
            .context()
            .parameter_constraints()
            .parameter(1)
            .expect("filename parameter");
        assert_eq!(parameter.binding_type(), Some(PgBuiltInType::text()));
        assert!(matches!(result.ast(), SemAst::SqliteMaintenance(value)
            if matches!(value.as_ref(), SqliteMaintenance::Vacuum(operation)
                if operation.database().as_ref().is_ok_and(|database| database.as_str() == "main") && operation.destination().is_some())));
        assert!(ast.deparse_sql(Dialect::sqlite())?.contains("?1"));
        Ok(())
    }

    #[rstest::rstest]
    #[case::numeric("VACUUM INTO 10", "sqlite_vacuum_destination_not_text")]
    #[case::null("VACUUM INTO NULL", "sqlite_vacuum_destination_not_text")]
    fn rejects_invalid_operands(#[case] sql: &str, #[case] code: &str) -> testresult::TestResult {
        let context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let mut cache = CacheContext::new();
        let result = SemAst::from_ast(&statement(sql, Dialect::sqlite()), context, &mut cache)?;
        assert!(result.context().has_reported_problem(code));
        let SemAst::SqliteMaintenance(operation) = result.ast() else {
            panic!("expected a maintenance outcome");
        };
        let SqliteMaintenance::Vacuum(vacuum) = operation.as_ref() else {
            panic!("expected a VACUUM outcome");
        };
        assert!(!vacuum.destination_valid());
        assert!(vacuum.destination().is_some());
        let next = SemAst::from_ast(
            &statement("SELECT 1", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(next.ast().result_columns().is_some());
        Ok(())
    }

    #[test]
    fn missing_database_keeps_destination_and_parameter_binding() -> testresult::TestResult {
        let context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let mut cache = CacheContext::new();
        let ast = statement("VACUUM missing INTO ?1", Dialect::sqlite());
        let result = SemAst::from_ast(&ast, context, &mut cache)?;

        let SemAst::SqliteMaintenance(operation) = result.ast() else {
            panic!("expected a maintenance outcome");
        };
        let SqliteMaintenance::Vacuum(vacuum) = operation.as_ref() else {
            panic!("expected a VACUUM outcome");
        };
        let rejection = vacuum.database().as_ref().expect_err("missing database");
        assert_eq!(rejection.name(), &["missing"]);
        assert_eq!(
            rejection.problem().code(),
            "sqlite_maintenance_database_missing"
        );
        assert!(
            result
                .context()
                .has_reported_problem("sqlite_maintenance_database_missing")
        );
        assert_eq!(
            vacuum
                .destination()
                .as_ref()
                .expect("analyzed destination")
                .get_type(),
            Some(PgBuiltInType::text()),
        );
        let parameter = result
            .context()
            .parameter_constraints()
            .parameter(1)
            .expect("filename parameter");
        assert_eq!(parameter.binding_type(), Some(PgBuiltInType::text()));

        let next = SemAst::from_ast(
            &statement("SELECT 1", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(next.ast().result_columns().is_some());
        Ok(())
    }
}
