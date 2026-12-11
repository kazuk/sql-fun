use std::sync::Arc;

use crate::{
    ast::{self, Dialect, Name, ObjectKind},
    context::{
        ParseContext,
        dependency::{
            DependencyDropAnalysis, DependencyIdentity, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::{CatalogName, FullName, ViewName},
    sem::{
        AnalysisError, AnalysisProblem, DropDependencyBehavior, Kind, OwnershipIdentity,
        SourcePathWithSpan, TriggerIdentity, ViewId,
        problem::ViewProblem,
        search_path::{
            DatabaseNameError, expand_relation_search_path, postgres_database,
            sqlite_ddl_search_schemas,
        },
    },
};

/// Resolution of one requested DROP VIEW target.
#[derive(Clone, Debug)]
pub enum DropViewLookup {
    /// A view at its effective catalog identity.
    Resolved(ViewId),
    /// No relation is visible under the requested name.
    Missing,
    /// A visible relation has a different kind.
    WrongKind(FullName, Kind),
    /// The explicit database is outside the current catalog.
    CrossDatabase,
    /// The explicit database is not recognized.
    UnknownDatabase,
}

impl DropViewLookup {
    /// The canonical view identity selected for removal.
    #[must_use]
    pub const fn as_resolved(&self) -> Option<ViewId> {
        if let Self::Resolved(id) = self {
            Some(*id)
        } else {
            None
        }
    }

    /// The visible relation that is ineligible for removal.
    #[must_use]
    pub const fn as_wrong_kind(&self) -> Option<(&FullName, Kind)> {
        if let Self::WrongKind(name, kind) = self {
            Some((name, *kind))
        } else {
            None
        }
    }

    /// Whether no relation was found in the selected namespace.
    #[must_use]
    pub const fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    /// Whether the catalog established that the database is absent.
    #[must_use]
    pub const fn is_unknown_database(&self) -> bool {
        matches!(self, Self::UnknownDatabase)
    }
}

/// The written target and its completed catalog lookup.
#[derive(Clone, Debug)]
pub struct DropViewTarget {
    requested: FullName,
    lookup: DropViewLookup,
}

impl DropViewTarget {
    /// Name and qualification supplied by the statement.
    pub const fn requested(&self) -> &FullName {
        &self.requested
    }

    /// Result of resolving the requested name.
    pub const fn lookup(&self) -> &DropViewLookup {
        &self.lookup
    }
}

/// A view drop and the outcome of its catalog validation.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct DropView {
    targets: Vec<DropViewTarget>,
    source: Option<SourcePathWithSpan>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropDependencyBehavior,
    removals: Vec<ViewId>,
    /// Resolved trigger identities removed by an applicable drop.
    trigger_removals: Vec<TriggerIdentity>,
    dependent_views: Vec<ViewId>,
    blocking_members: Vec<FullName>,
    #[getter(copy)]
    applicable: bool,
    #[getter(copy)]
    materialized: bool,
    #[getter(skip)]
    dependency_removals: Vec<DependencyRegistration>,
}

impl DropView {
    pub(crate) fn analyze(
        ast: &ast::DropView,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        Self::analyze_targets(
            ast.targets(),
            ast.if_exists(),
            ast.behavior(),
            false,
            context,
        )
    }

    pub(crate) fn analyze_materialized(
        ast: &ast::DropMaterializedView,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        Self::analyze_targets(
            ast.targets(),
            ast.if_exists(),
            ast.behavior(),
            true,
            context,
        )
    }

    fn analyze_targets(
        targets: &[Name],
        if_exists: bool,
        behavior: ast::DropBehavior,
        materialized: bool,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            targets: Vec::new(),
            source: context.get_source_path_with_span().cloned(),
            if_exists,
            behavior: DropDependencyBehavior::from_ast(&behavior),
            removals: Vec::new(),
            trigger_removals: Vec::new(),
            dependent_views: Vec::new(),
            blocking_members: Vec::new(),
            applicable: true,
            materialized,
            dependency_removals: Vec::new(),
        };
        for name in targets {
            statement.resolve_target(FullName::from_ast_name(name)?, context)?;
        }
        if context.dialect() == Dialect::postgres()
            && statement.applicable
            && !statement.removals.is_empty()
        {
            statement.resolve_registered_dependencies(context)?;
        }
        if statement.applicable {
            statement.resolve_trigger_removals(context)?;
        }
        Ok(statement)
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }

    pub(crate) fn application_roots(&self) -> impl Iterator<Item = ViewId> + '_ {
        self.removals
            .iter()
            .filter(|id| !self.dependent_views.contains(id))
            .copied()
    }

    fn resolve_trigger_removals(
        &mut self,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let sqlite = context.dialect() == Dialect::sqlite();
        // Turso 0.8.3 leaves trigger entries when removing a view.
        if sqlite && Self::is_turso(context) {
            return Ok(());
        }
        for id in &self.removals {
            let Some((name, view)) = context.get_view_by_id(*id) else {
                return AnalysisError::raise_unexpected_input("DROP VIEW definition missing");
            };
            if let Some(triggers) = view.triggers() {
                self.trigger_removals
                    .extend(triggers.names().iter().map(|trigger| {
                        if sqlite {
                            TriggerIdentity::sqlite(trigger)
                        } else {
                            TriggerIdentity::postgres(name, trigger)
                        }
                    }));
            }
        }
        Ok(())
    }

    fn is_turso(context: &impl ParseContext) -> bool {
        context
            .metadata()
            .engine()
            .as_custom()
            .is_some_and(|engine| engine.eq_ignore_ascii_case("turso"))
    }

    fn resolve_target(
        &mut self,
        request: FullName,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let sqlite = context.dialect() == Dialect::sqlite();
        let turso = sqlite && Self::is_turso(context);
        let outcome = if sqlite {
            Self::lookup_sqlite(&request, context, turso)
        } else {
            Self::lookup_postgres(&request, self.materialized, context)
        };
        let problem = match &outcome {
            DropViewLookup::Resolved(id) => {
                if !self.removals.contains(id) {
                    self.removals.push(*id);
                }
                None
            }
            DropViewLookup::Missing if self.if_exists => None,
            DropViewLookup::Missing => Some(AnalysisProblem::view_not_found(
                &ViewName::from_full_name(&request),
            )),
            DropViewLookup::WrongKind(..) if turso && self.if_exists => None,
            DropViewLookup::WrongKind(..) if turso => Some(AnalysisProblem::view_not_found(
                &ViewName::from_full_name(&request),
            )),
            DropViewLookup::UnknownDatabase if sqlite && !turso && self.if_exists => None,
            DropViewLookup::UnknownDatabase if sqlite && !turso => Some(
                AnalysisProblem::view_not_found(&ViewName::from_full_name(&request)),
            ),
            DropViewLookup::WrongKind(name, kind) => Some(AnalysisProblem::view(
                &ViewProblem::drop_wrong_kind(name, *kind),
            )),
            DropViewLookup::UnknownDatabase => Some(AnalysisProblem::view(
                &ViewProblem::DropUnknownDatabase((&request).into()),
            )),
            DropViewLookup::CrossDatabase => Some(AnalysisProblem::view(
                &ViewProblem::drop_cross_database(&request),
            )),
        };
        self.targets.push(DropViewTarget {
            requested: request,
            lookup: outcome,
        });
        if let Some(problem) = problem {
            self.applicable = false;
            context.report_analysis_problem(problem)?;
        }
        Ok(())
    }

    fn bind_visible_view(context: &impl ParseContext, name: &FullName) -> DropViewLookup {
        match context.get_view_impl(name) {
            Some(view) => DropViewLookup::Resolved(view.id()),
            None => DropViewLookup::Missing,
        }
    }

    fn lookup_postgres(
        request: &FullName,
        materialized: bool,
        context: &impl ParseContext,
    ) -> DropViewLookup {
        match postgres_database(request.catalog().map(CatalogName::as_str), context) {
            Ok(()) => {}
            Err(DatabaseNameError::Related(_)) => return DropViewLookup::CrossDatabase,
            Err(_) => return DropViewLookup::UnknownDatabase,
        }
        let name = FullName::new(&None, &request.schema().cloned(), request.name());
        match expand_relation_search_path(context, &name, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        }) {
            Some((name, Kind::View)) if !materialized => Self::bind_visible_view(context, &name),
            Some((name, Kind::MaterializedView)) if materialized => {
                Self::bind_visible_view(context, &name)
            }
            Some((name, kind)) => DropViewLookup::WrongKind(name, kind),
            None => DropViewLookup::Missing,
        }
    }

    fn lookup_sqlite(
        request: &FullName,
        context: &impl ParseContext,
        turso: bool,
    ) -> DropViewLookup {
        let relation = |key: &FullName| {
            let identity = context.sqlite_relation_identity(key)?;
            context.object_kind(&identity).map(|kind| (identity, kind))
        };
        let found = if let Some(schema) = request.schema() {
            let Some(schema) = context.sqlite_database(schema.as_str()) else {
                return DropViewLookup::UnknownDatabase;
            };
            relation(&request.replace_schema(&schema))
        } else {
            sqlite_ddl_search_schemas(context)
                .iter()
                .find_map(|schema| relation(&request.replace_schema(schema)))
        };
        match found {
            Some((name, Kind::View)) => Self::bind_visible_view(context, &name),
            Some((name, Kind::MaterializedView)) if turso => {
                Self::bind_visible_view(context, &name)
            }
            Some((name, kind)) => DropViewLookup::WrongKind(name, kind),
            None => DropViewLookup::Missing,
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod test_sqlite {
    use crate::{
        ast::Dialect,
        context::ViewInfoRead,
        names::{FullName, SchemaName},
        parse_statements,
        sem::{Kind, SemAst, ViewLike},
        test_helpers::{TestParseContext, column_rename::sqlite_schema, create_cache_context},
    };

    #[test]
    fn resolves_attached_names_and_definitive_misses() -> testresult::TestResult {
        let fixture = sqlite_schema(&["CREATE VIEW v AS SELECT 1 n"])?;
        let definition = fixture
            .get_view_impl(&FullName::with_schema("main", "v"))
            .cloned();
        let definition = definition.unwrap();
        let definition = definition.ordinary_definition().unwrap();

        let oracle = rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch(
            "ATTACH ':memory:' AS zeta; ATTACH ':memory:' AS alpha;
            CREATE VIEW zeta.v AS SELECT 1; CREATE VIEW alpha.v AS SELECT 2;
            CREATE TABLE temp.blocked (n); CREATE VIEW main.blocked AS SELECT 1;",
        )?;
        for engine in ["SQLite", "Turso"] {
            let mut context = TestParseContext::default().with_index_maintenance_engine(engine)?;
            for schema in ["zeta", "alpha"] {
                context.setup_sqlite_attachment(SchemaName::from(schema));
                context.set_get_view_impl_result(
                    &FullName::with_schema(schema, "v"),
                    &Some(ViewLike::from(definition)),
                );
            }
            context.set_get_search_path_result(&["main", "zeta", "alpha"].map(SchemaName::from));
            context.setup_maintenance_table(&FullName::with_schema("temp", "blocked"));
            context.set_get_view_impl_result(
                &FullName::with_schema("main", "blocked"),
                &Some(ViewLike::from(definition)),
            );

            for (sql, expected) in [
                ("DROP VIEW V", FullName::with_schema("zeta", "v")),
                (
                    "DROP VIEW IF EXISTS ALPHA.V",
                    FullName::with_schema("alpha", "v"),
                ),
            ] {
                let statement = parse_statements(sql, Dialect::sqlite()).next().unwrap()?;
                let ast = SemAst::from_ast_node(
                    statement.node(),
                    &mut context,
                    &mut create_cache_context(),
                )?;
                let drop = ast.as_drop_view().unwrap();
                assert!(drop.applicable());
                assert_eq!(
                    drop.removals(),
                    &[context.get_view_impl(&expected).unwrap().id()]
                );
            }

            for (sql, sqlite_applies, turso_applies) in [
                ("DROP VIEW absent", false, false),
                ("DROP VIEW IF EXISTS alpha.absent", true, true),
                ("DROP VIEW absent_db.v", false, false),
                ("DROP VIEW IF EXISTS absent_db.v", true, false),
                ("DROP VIEW blocked", false, false),
                ("DROP VIEW IF EXISTS blocked", false, true),
            ] {
                let statement = parse_statements(sql, Dialect::sqlite()).next().unwrap()?;
                let count = context.reported_problem_count();
                let ast = SemAst::from_ast_node(
                    statement.node(),
                    &mut context,
                    &mut create_cache_context(),
                )?;
                let drop = ast.as_drop_view().unwrap();
                let applies = if engine == "SQLite" {
                    assert_eq!(oracle.execute_batch(sql).is_ok(), sqlite_applies, "{sql}");
                    sqlite_applies
                } else {
                    turso_applies
                };
                assert_eq!(drop.applicable(), applies, "{sql}, {engine}");
                assert!(drop.removals().is_empty(), "{sql}");
                assert_eq!(
                    context.reported_problem_count() - count,
                    usize::from(!applies)
                );
                let lookup = drop.targets()[0].lookup();
                if sql.contains("absent_db.") {
                    assert!(lookup.is_unknown_database());
                } else if sql.ends_with("blocked") {
                    assert_eq!(
                        lookup.as_wrong_kind(),
                        Some((&FullName::with_schema("temp", "blocked"), Kind::Table))
                    );
                } else {
                    assert!(lookup.is_missing());
                }
            }
        }
        oracle.execute_batch("DROP VIEW v")?;
        assert_eq!(
            oracle.query_row("SELECT * FROM v", [], |row| row.get::<_, i64>(0))?,
            2
        );
        Ok(())
    }
}

impl DropView {
    fn resolve_registered_dependencies(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let targets: Vec<_> = self
            .removals
            .iter()
            .copied()
            .map(DependencyIdentity::View)
            .collect();
        match DependencyDropAnalysis::default().resolve_all(
            context,
            &targets,
            self.behavior.is_cascade(),
        )? {
            Ok(removals) => self.dependency_removals = removals,
            Err(dependent) => {
                self.applicable = false;
                let Some(name) = dependent.diagnostic_name(context) else {
                    return AnalysisError::raise_unexpected_input(
                        "view removal blocked by a dependency without a relation",
                    );
                };
                context.report_analysis_problem(AnalysisProblem::view(
                    &ViewProblem::drop_dependency(name),
                ))?;
                return Ok(());
            }
        }
        let planned = Arc::new(self.clone());
        let source = DependencyRemovalSource::from_view_drop(&planned)
            .with_dependents(&self.dependency_removals);
        for edge in &self.dependency_removals {
            if edge.supports_removal_in(context, source)? {
                continue;
            }
            let Some(name) = edge.dependent().diagnostic_name(context) else {
                return AnalysisError::raise_unexpected_input("dependent column has no relation");
            };
            self.applicable = false;
            context.report_analysis_problem(AnalysisProblem::view(
                &ViewProblem::drop_dependency(name),
            ))?;
            return Ok(());
        }
        self.dependent_views
            .extend(
                self.dependency_removals
                    .iter()
                    .filter_map(|edge| match edge.dependent() {
                        DependencyIdentity::View(id) => Some(*id),
                        _ => None,
                    }),
            );
        self.validate_extension_membership(context)?;
        if self.applicable {
            self.removals.extend(self.dependent_views.iter().cloned());
        }
        Ok(())
    }

    fn validate_extension_membership(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        for id in self.removals.iter().chain(&self.dependent_views) {
            let Some((name, view)) = context.get_view_by_id(*id) else {
                return AnalysisError::raise_unexpected_input("DROP VIEW definition missing");
            };
            let kind = if view.is_materialized() {
                ObjectKind::MATERIALIZED_VIEW
            } else {
                ObjectKind::VIEW
            };
            let member = OwnershipIdentity::named(kind, name);
            if let Some(extension) = context.extension_membership(&member)
                && context.active_extension() != Some(extension)
            {
                if self.dependent_views.contains(id) {
                    if self.applicable {
                        return Err(AnalysisError::unexpected_input_error(
                            "cascading to an extension-owned view is unsupported (#1197)",
                        ));
                    }
                    continue;
                }
                self.applicable = false;
                self.blocking_members.push(name.clone());
                context.report_analysis_problem(AnalysisProblem::view(
                    &ViewProblem::drop_extension_member(name),
                ))?;
            }
        }
        Ok(())
    }
}
