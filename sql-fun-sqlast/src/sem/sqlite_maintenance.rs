//! SQLite maintenance operations and their statically resolved operands.

use crate::{
    CacheContext,
    ast::{Expr, Name, Vacuum},
    context::ParseContext,
    error::AnalysisError,
    names::{FullName, SchemaName, ViewName},
    sem::{
        AnalysisProblem, PgBuiltInType, ScalarAnalysisContext, SemAst, SemScalarExpr,
        SemanticVisitor, parameter_resolution::ParameterResolution,
        search_path::expand_relation_search_path,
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
    Reindex(ReindexTarget),
    /// Optimize eligible Turso indexes.
    OptimizeIndex(OptimizeIndexTarget),
    /// Rebuild or copy a database.
    Vacuum(VacuumOperation),
}

/// Resolved scope or rejection for Reindex.
#[derive(Clone, Debug)]
pub enum ReindexTarget {
    /// All eligible indexes.
    All,
    /// The scope selected by a named operation.
    Rebuild(Box<ReindexSelection>),
    /// A rejected operation.
    Rejected(Box<RejectedMaintenance>),
}

impl ReindexTarget {
    /// Select all eligible indexes.
    pub const fn all() -> Self {
        Self::All
    }

    /// Record a named selection.
    pub fn named(selection: ReindexSelection) -> Self {
        Self::Rebuild(Box::new(selection))
    }

    /// Record an operation rejected during analysis.
    pub const fn rejected(rejection: Box<RejectedMaintenance>) -> Self {
        Self::Rejected(rejection)
    }

    /// Whether this operation selects all eligible indexes.
    pub const fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    /// Inspect the named selection.
    pub fn selection(&self) -> Option<&ReindexSelection> {
        match self {
            Self::Rebuild(selection) => Some(selection),
            _ => None,
        }
    }

    /// Inspect a rejection.
    pub fn rejection(&self) -> Option<&RejectedMaintenance> {
        match self {
            Self::Rejected(rejection) => Some(rejection),
            _ => None,
        }
    }
}

/// Resolved scope or rejection for OptimizeIndex.
#[derive(Clone, Debug)]
pub enum OptimizeIndexTarget {
    /// All eligible indexes.
    All,
    /// The scope selected by a named operation.
    Optimize(OptimizeIndexSelection),
    /// A rejected operation.
    Rejected(Box<RejectedMaintenance>),
}

impl OptimizeIndexTarget {
    /// Select all eligible indexes.
    pub const fn all() -> Self {
        Self::All
    }

    /// Record a named selection.
    pub const fn named(index: FullName, eligible: bool) -> Self {
        Self::Optimize(OptimizeIndexSelection { index, eligible })
    }

    /// Record an operation rejected during analysis.
    pub const fn rejected(rejection: Box<RejectedMaintenance>) -> Self {
        Self::Rejected(rejection)
    }

    /// Whether this operation selects all eligible indexes.
    pub const fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    /// Inspect the named selection.
    pub const fn selection(&self) -> Option<&OptimizeIndexSelection> {
        match self {
            Self::Optimize(selection) => Some(selection),
            _ => None,
        }
    }

    /// Inspect a rejection.
    pub fn rejection(&self) -> Option<&RejectedMaintenance> {
        match self {
            Self::Rejected(rejection) => Some(rejection),
            _ => None,
        }
    }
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

fn is_turso(context: &impl ParseContext) -> bool {
    context
        .metadata()
        .engine()
        .as_custom()
        .is_some_and(|engine| engine.eq_ignore_ascii_case("turso"))
}

fn qualified_target(
    name: &Name,
    context: &mut impl ParseContext,
) -> Result<Result<FullName, Box<RejectedMaintenance>>, AnalysisError> {
    match name.parts() {
        [local] => Ok(Ok(FullName::from_local_name(local))),
        [database, local] => {
            if let Some(resolved) = context.sqlite_database(database) {
                return Ok(Ok(FullName::with_schema(resolved.as_str(), local)));
            }
            let problem = AnalysisProblem::sqlite_maintenance_database_missing(database);
            RejectedMaintenance::report(name, problem, context).map(Err)
        }
        _ => Err(AnalysisError::unexpected_input_error(
            "index maintenance target",
        )),
    }
}

impl ReindexTarget {
    fn resolve(
        name: Option<&Name>,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let Some(name) = name else {
            return Ok(Self::all());
        };
        let requested = match qualified_target(name, context)? {
            Ok(requested) => requested,
            Err(rejection) => return Ok(Self::rejected(rejection)),
        };
        if let Some(selection) = ReindexSelection::resolve(&requested, context) {
            return Ok(Self::named(selection));
        }
        let problem = AnalysisProblem::SqliteReindexTargetMissing((&requested).into());
        RejectedMaintenance::report(name, problem, context).map(Self::rejected)
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod reindex_target_tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        sem::SemAst,
        test_helpers::{TestParseContext, public_analysis_statement as statement},
    };

    #[test]
    fn bare_reindex_selects_all_indexes() -> testresult::TestResult {
        let oracle = rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch("CREATE TABLE t(a); CREATE INDEX idx ON t(a); REINDEX;")?;
        let context = TestParseContext::default()
            .with_index_maintenance_engine("SQLite")?
            .with_maintenance_index("idx")?;
        let result = SemAst::from_ast(
            &statement("REINDEX", Dialect::sqlite()),
            context,
            &mut CacheContext::new(),
        )?;
        assert!(
            result
                .ast()
                .as_sqlite_maintenance()
                .unwrap()
                .as_reindex()
                .unwrap()
                .is_all()
        );
        assert_eq!(result.context().create_indexes_len(), 1);
        Ok(())
    }

    #[test]
    fn retains_missing_target_and_continues() -> testresult::TestResult {
        let oracle = rusqlite::Connection::open_in_memory()?;
        assert!(oracle.execute_batch("REINDEX missing").is_err());
        let mut cache = CacheContext::new();
        let result = SemAst::from_ast(
            &statement("REINDEX missing", Dialect::sqlite()),
            TestParseContext::default().with_index_maintenance_engine("SQLite")?,
            &mut cache,
        )?;
        let rejection = result
            .ast()
            .as_sqlite_maintenance()
            .unwrap()
            .as_reindex()
            .unwrap()
            .rejection()
            .unwrap();
        assert_eq!(rejection.problem().code(), "sqlite_reindex_target_missing");
        assert!(
            result
                .context()
                .has_reported_problem("sqlite_reindex_target_missing")
        );
        let next = SemAst::from_ast(
            &statement("SELECT 1", Dialect::sqlite()),
            result.into_context(),
            &mut cache,
        )?;
        assert!(next.ast().result_columns().is_some());
        Ok(())
    }
}

impl OptimizeIndexTarget {
    fn resolve(
        name: Option<&Name>,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        if !is_turso(context) {
            let name = name.cloned().unwrap_or_default();
            return RejectedMaintenance::report(
                &name,
                AnalysisProblem::TursoOptimizeIndexRequired,
                context,
            )
            .map(Self::rejected);
        }
        let Some(name) = name else {
            return Ok(Self::all());
        };
        let requested = match qualified_target(name, context)? {
            Ok(requested) => requested,
            Err(rejection) => return Ok(Self::rejected(rejection)),
        };
        if let Some(index) = context.sqlite_maintenance_index(&requested) {
            let eligible =
                context.index_has_custom_method(&index) && !context.index_is_backing_btree(&index);
            return Ok(Self::named(index, eligible));
        }
        let problem = AnalysisProblem::TursoOptimizeIndexMissing((&requested).into());
        RejectedMaintenance::report(name, problem, context).map(Self::rejected)
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod optimize_target_tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        names::FullName,
        sem::SemAst,
        test_helpers::{TestParseContext, public_analysis_statement as statement},
    };

    #[rstest::rstest]
    #[case::ordinary_index(false, false, false)]
    #[case::index_method(true, false, true)]
    #[case::backing_btree(true, true, false)]
    fn uses_index_method_facts(
        #[case] custom: bool,
        #[case] backing: bool,
        #[case] eligible: bool,
    ) -> testresult::TestResult {
        let index = FullName::with_schema("main", "idx");
        let mut context = TestParseContext::default()
            .with_index_maintenance_engine("Turso")?
            .with_maintenance_index("idx")?;
        if custom {
            context.setup_turso_method_index(&index, backing);
        }
        let mut cache = CacheContext::new();
        let all = SemAst::from_ast(
            &statement("OPTIMIZE INDEX", Dialect::sqlite()),
            context,
            &mut cache,
        )?;
        assert!(
            all.ast()
                .as_sqlite_maintenance()
                .unwrap()
                .as_optimize_index()
                .unwrap()
                .is_all()
        );
        let named = SemAst::from_ast(
            &statement("OPTIMIZE INDEX main.idx", Dialect::sqlite()),
            all.into_context(),
            &mut cache,
        )?;
        let selection = named
            .ast()
            .as_sqlite_maintenance()
            .unwrap()
            .as_optimize_index()
            .unwrap()
            .selection()
            .unwrap();
        assert_eq!(selection.index(), &index);
        assert_eq!(*selection.eligible(), eligible);
        Ok(())
    }

    #[rstest::rstest]
    #[case::sqlite("SQLite", "OPTIMIZE INDEX", "turso_optimize_index_required")]
    #[case::missing("Turso", "OPTIMIZE INDEX main.missing", "turso_optimize_index_missing")]
    fn retains_rejection(
        #[case] engine: &str,
        #[case] sql: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let result = SemAst::from_ast(
            &statement(sql, Dialect::sqlite()),
            TestParseContext::default().with_index_maintenance_engine(engine)?,
            &mut CacheContext::new(),
        )?;
        let rejection = result
            .ast()
            .as_sqlite_maintenance()
            .unwrap()
            .as_optimize_index()
            .unwrap()
            .rejection()
            .unwrap();
        assert_eq!(rejection.problem().code(), diagnostic);
        assert!(result.context().has_reported_problem(diagnostic));
        Ok(())
    }
}

impl ReindexSelection {
    fn resolve(name: &FullName, context: &impl ParseContext) -> Option<Self> {
        let turso = is_turso(context);
        let unqualified = name.schema().is_none();
        let expressions =
            !turso && unqualified && name.name().as_str().eq_ignore_ascii_case("expressions");
        if unqualified && let Some(collation) = Self::registered_collation(name, context) {
            return Some(Self {
                expressions,
                collation: Some(collation),
                ..Self::default()
            });
        }
        let locale = if unqualified && turso {
            context.turso_locale_collation(name)
        } else {
            None
        };
        if let Some(collation) = locale.as_ref()
            && context.index_uses_collation(collation)
        {
            return Some(Self {
                collation: locale,
                ..Self::default()
            });
        }
        let relation =
            expand_relation_search_path(context, name, |key| context.sqlite_relation_identity(key));
        let index = if turso && relation.is_some() {
            None
        } else {
            context.sqlite_maintenance_index(name)
        };
        let collation = locale.filter(|_| relation.is_none() && index.is_none());
        if expressions || collation.is_some() || relation.is_some() || index.is_some() {
            Some(Self {
                expressions,
                collation,
                relation,
                index,
            })
        } else {
            None
        }
    }

    fn registered_collation(name: &FullName, context: &impl ParseContext) -> Option<FullName> {
        let builtin = context.builtin_sqlite_collation(name);
        if builtin.is_some() || is_turso(context) {
            builtin
        } else {
            context.sqlite_registered_collation(name)
        }
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod reindex_selection_tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        names::FullName,
        sem::SemAst,
        test_helpers::{TestParseContext, public_analysis_statement as statement},
    };

    #[rstest::rstest]
    #[case::keyword(
        "REINDEX EXPRESSIONS",
        Some("expressions"),
        true,
        Some("expressions"),
        None
    )]
    #[case::quoted(
        "REINDEX \"ExPrEsSiOnS\"",
        Some("expressions"),
        true,
        Some("expressions"),
        None
    )]
    #[case::qualified(
        "REINDEX main.expressions",
        Some("expressions"),
        false,
        Some("expressions"),
        None
    )]
    #[case::expressions_only("REINDEX EXPRESSIONS", None, true, None, None)]
    #[case::collation("REINDEX nocase", Some("nocase"), false, None, Some("nocase"))]
    fn resolves_sqlite_scopes(
        #[case] sql: &str,
        #[case] index: Option<&str>,
        #[case] expressions: bool,
        #[case] selected_index: Option<&str>,
        #[case] collation: Option<&str>,
    ) -> testresult::TestResult {
        let oracle = rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch(
            "CREATE TABLE t(a TEXT COLLATE nocase); CREATE INDEX expression_index ON t(lower(a));",
        )?;
        let mut context = TestParseContext::default().with_index_maintenance_engine("SQLite")?;
        if let Some(index) = index {
            oracle.execute_batch(&format!("CREATE INDEX {index} ON t(a)"))?;
            context = context.with_maintenance_index(index)?;
        }
        oracle.execute_batch(sql)?;

        let result = SemAst::from_ast(
            &statement(sql, Dialect::sqlite()),
            context,
            &mut CacheContext::new(),
        )?;
        let selection = result
            .ast()
            .as_sqlite_maintenance()
            .unwrap()
            .as_reindex()
            .unwrap()
            .selection()
            .unwrap();
        assert_eq!(*selection.expressions(), expressions);
        assert_eq!(
            *selection.index(),
            selected_index.map(|index| FullName::with_schema("main", index))
        );
        assert_eq!(
            *selection.collation(),
            collation.map(FullName::from_local_name)
        );
        assert!(result.ast().result_columns().is_none());
        assert_eq!(
            result.context().create_indexes_len(),
            usize::from(index.is_some())
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::locale_referenced(true, false)]
    #[case::fallback_to_index(false, false)]
    #[case::fallback_to_table(false, true)]
    fn turso_locale_falls_back_when_no_index_uses_it(
        #[case] referenced: bool,
        #[case] table: bool,
    ) -> testresult::TestResult {
        let locale = FullName::from_local_name("de");
        let identity = FullName::with_schema("main", "de");
        let mut context = TestParseContext::default().with_index_maintenance_engine("Turso")?;
        if table {
            context.setup_maintenance_table(&identity);
        } else {
            context = context.with_maintenance_index("de")?;
        }
        context.setup_turso_locale(&locale, referenced);
        let result = SemAst::from_ast(
            &statement("REINDEX de", Dialect::sqlite()),
            context,
            &mut CacheContext::new(),
        )?;
        let selection = result
            .ast()
            .as_sqlite_maintenance()
            .unwrap()
            .as_reindex()
            .unwrap()
            .selection()
            .unwrap();
        assert_eq!(
            selection.collation().as_ref(),
            if referenced { Some(&locale) } else { None }
        );
        assert_eq!(
            selection.relation().as_ref(),
            if !referenced && table {
                Some(&identity)
            } else {
                None
            }
        );
        assert_eq!(
            selection.index().as_ref(),
            if !referenced && !table {
                Some(&identity)
            } else {
                None
            }
        );
        Ok(())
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

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod target_tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        names::{FullName, SchemaName, TableName},
        sem::{AnalyzeTarget, CreateIndex, IndexElementCollection, SemAst, SqliteMaintenance},
        test_helpers::{
            TestParseContext, public_analysis_statement as statement,
            set_search_path as configure_search_path,
        },
    };

    #[test]
    fn resolves_database_and_index_names_from_the_selected_catalog() -> testresult::TestResult {
        let mut context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let database = SchemaName::from("Aux");
        context.setup_sqlite_attachment(database.clone());
        configure_search_path(&mut context, &["main", database.as_str()]);
        let name = FullName::with_schema("Aux", "Names");
        let index = CreateIndex::new(
            &name,
            &TableName::from(FullName::with_schema("Aux", "t")),
            &IndexElementCollection::default(),
        );
        context = index.analyze_generated_and_apply(context)?;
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
    /// Inspect a SQLite or Turso maintenance operation.
    pub fn as_sqlite_maintenance(&self) -> Option<&SqliteMaintenance> {
        match self {
            Self::SqliteMaintenance(operation) => Some(operation),
            _ => None,
        }
    }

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
    /// Construct a rebuild operation.
    pub const fn reindex(target: ReindexTarget) -> Self {
        Self::Reindex(target)
    }

    /// Inspect a rebuild operation.
    pub const fn as_reindex(&self) -> Option<&ReindexTarget> {
        match self {
            Self::Reindex(target) => Some(target),
            _ => None,
        }
    }

    /// Construct an index optimization operation.
    pub const fn optimize_index(target: OptimizeIndexTarget) -> Self {
        Self::OptimizeIndex(target)
    }

    /// Inspect an index optimization operation.
    pub const fn as_optimize_index(&self) -> Option<&OptimizeIndexTarget> {
        match self {
            Self::OptimizeIndex(target) => Some(target),
            _ => None,
        }
    }

    pub(crate) fn analyze_reindex(
        target: Option<&Name>,
        context: &mut impl ParseContext,
    ) -> Result<SemAst, AnalysisError> {
        let target = ReindexTarget::resolve(target, context)?;
        Ok(SemAst::sqlite_maintenance(Self::reindex(target)))
    }

    pub(crate) fn analyze_optimize_index(
        target: Option<&Name>,
        context: &mut impl ParseContext,
    ) -> Result<SemAst, AnalysisError> {
        let target = OptimizeIndexTarget::resolve(target, context)?;
        Ok(SemAst::sqlite_maintenance(Self::optimize_index(target)))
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

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod tests {
    use crate::{
        CacheContext,
        ast::Dialect,
        context::ParseContext,
        sem::{PgBuiltInType, SemAst, SqliteMaintenance},
        test_helpers,
        test_helpers::{TestParseContext, public_analysis_statement as statement},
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
        let context = test_helpers::apply_sqlite(
            test_helpers::sqlite_context(),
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
            test_helpers::sqlite_context(),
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
