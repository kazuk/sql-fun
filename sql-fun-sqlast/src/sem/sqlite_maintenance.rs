//! SQLite maintenance operations and their statically resolved operands.

use crate::{
    CacheContext,
    ast::{Expr, Name, Vacuum},
    context::ParseContext,
    error::AnalysisError,
    names::{FullName, SchemaName, ViewName},
    sem::{
        PgBuiltInType, ScalarAnalysisContext, SemAst, SemScalarExpr,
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
}

/// Statically analyzed SQLite maintenance operation.
#[derive(Clone, Debug)]
pub enum SqliteMaintenance {
    /// Refresh planner statistics.
    Analyze(AnalyzeTarget),
    /// Rebuild or copy a database.
    Vacuum(VacuumOperation),
}

/// Bound SQLite database rebuild or copy.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct VacuumOperation {
    /// Source database.
    database: SchemaName,
    /// Destination expression for VACUUM INTO.
    destination: Option<Box<SemScalarExpr>>,
}

impl AnalyzeTarget {
    fn resolve(name: &Name, context: &impl ParseContext) -> Result<Self, AnalysisError> {
        let ([local] | [_, local]) = name.parts() else {
            return Err(AnalysisError::unexpected_input_error("ANALYZE target"));
        };
        let requested = if let [database, _] = name.parts() {
            let database = SqliteMaintenance::require_database(database, context)?;
            FullName::with_schema(database.as_str(), local)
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
        Err(AnalysisError::unexpected_input_error(&format!(
            "ANALYZE target {requested} does not exist"
        )))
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
            Self::require_database(database, context)?
        } else {
            SchemaName::from("main")
        };
        let destination = statement
            .destination()
            .as_ref()
            .map(|expression| Self::analyze_destination(expression, context, cache).map(Box::new))
            .transpose()?;
        Ok(SemAst::sqlite_maintenance(Self::Vacuum(VacuumOperation {
            database,
            destination,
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
        if destination
            .as_const()
            .is_some_and(|value| value.as_string().is_none())
        {
            return Err(AnalysisError::unexpected_input_error(
                "VACUUM INTO requires a text filename",
            ));
        }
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

    fn require_database(
        name: &str,
        context: &impl ParseContext,
    ) -> Result<SchemaName, AnalysisError> {
        context.sqlite_database(name).ok_or_else(|| {
            AnalysisError::unexpected_input_error(&format!("unknown SQLite database {name}"))
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        context::ParseContext,
        names::{FullName, SchemaName, TableName},
        sem::{
            AnalyzeTarget, CreateIndex, IndexElementCollection, PgBuiltInType, SemAst,
            SqliteMaintenance,
        },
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
                if operation.database().as_str() == "main" && operation.destination().is_some())));
        assert!(ast.deparse_sql(Dialect::sqlite())?.contains("?1"));
        Ok(())
    }

    #[rstest::rstest]
    #[case::missing_target("ANALYZE missing", "does not exist")]
    #[case::unknown_database("VACUUM missing", "unknown SQLite database")]
    #[case::numeric("VACUUM INTO 10", "requires a text filename")]
    #[case::null("VACUUM INTO NULL", "requires a text filename")]
    fn rejects_invalid_operands(#[case] sql: &str, #[case] message: &str) {
        let context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let result = SemAst::from_ast(
            &statement(sql, Dialect::sqlite()),
            context,
            &mut CacheContext::new(),
        );
        let error = result.err().expect("invalid maintenance operand");
        assert!(error.to_string().contains(message), "{error}");
    }
}
