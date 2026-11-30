use crate::{
    ast::{self, Dialect, ObjectKind},
    context::ParseContext,
    names::{CatalogName, FullName, TableName, ViewName},
    sem::{
        AnalysisError, AnalysisProblem, DropDependencyBehavior, Kind, OwnershipIdentity,
        SourcePathWithSpan,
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
    Resolved(FullName),
    /// No relation is visible under the requested name.
    Missing,
    /// A visible relation has a different kind.
    WrongKind(FullName, Kind),
    /// The explicit database is outside the current catalog.
    CrossDatabase,
    /// The explicit database is not recognized.
    UnknownDatabase,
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

/// DROP VIEW and the outcome of its catalog validation.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct DropView {
    targets: Vec<DropViewTarget>,
    source: Option<SourcePathWithSpan>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropDependencyBehavior,
    removals: Vec<FullName>,
    dependent_views: Vec<FullName>,
    blocking_members: Vec<FullName>,
    #[getter(copy)]
    applicable: bool,
}

impl DropView {
    pub(crate) fn analyze(
        ast: &ast::DropView,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            targets: Vec::new(),
            source: context.get_source_path_with_span().cloned(),
            if_exists: ast.if_exists(),
            behavior: DropDependencyBehavior::from_ast(&ast.behavior()),
            removals: Vec::new(),
            dependent_views: Vec::new(),
            blocking_members: Vec::new(),
            applicable: true,
        };
        for name in ast.targets() {
            statement.resolve_target(FullName::from_ast_name(name)?, context)?;
        }
        if context.dialect() == Dialect::postgres()
            && statement.applicable
            && !statement.removals.is_empty()
        {
            statement.validate_dependencies(context)?;
        }
        Ok(statement)
    }

    fn resolve_target(
        &mut self,
        request: FullName,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let sqlite = context.dialect() == Dialect::sqlite();
        let turso = sqlite
            && context
                .metadata()
                .engine()
                .as_custom()
                .is_some_and(|engine| engine.eq_ignore_ascii_case("turso"));
        let outcome = if sqlite {
            Self::lookup_sqlite(&request, context, turso)
        } else {
            Self::lookup_postgres(&request, context)
        };
        let problem = match &outcome {
            DropViewLookup::Resolved(name) => {
                if !self.removals.contains(name) {
                    self.removals.push(name.clone());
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

    fn lookup_postgres(request: &FullName, context: &impl ParseContext) -> DropViewLookup {
        match postgres_database(request.catalog().map(CatalogName::as_str), context) {
            Ok(()) => {}
            Err(DatabaseNameError::Related(_)) => return DropViewLookup::CrossDatabase,
            Err(_) => return DropViewLookup::UnknownDatabase,
        }
        let name = FullName::new(&None, &request.schema().cloned(), request.name());
        match expand_relation_search_path(context, &name, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        }) {
            Some((name, Kind::View)) => DropViewLookup::Resolved(name),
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
            Some((name, Kind::View)) => DropViewLookup::Resolved(name),
            Some((name, Kind::MaterializedView)) if turso => DropViewLookup::Resolved(name),
            Some((name, kind)) => DropViewLookup::WrongKind(name, kind),
            None => DropViewLookup::Missing,
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod test_sqlite {
    use crate::{
        ast::Dialect,
        context::{ViewInfoRead, ViewInfoWrite},
        names::{FullName, SchemaName},
        parse_statements,
        sem::{DropViewLookup, Kind, SemAst},
        test_helpers::{TestParseContext, column_rename::sqlite_schema, create_cache_context},
    };

    #[test]
    fn resolves_attached_names_and_definitive_misses() -> testresult::TestResult {
        let fixture = sqlite_schema(&["CREATE VIEW v AS SELECT 1 n"])?;
        let definition = fixture
            .get_view_impl(&FullName::with_schema("main", "v"))
            .cloned();
        assert!(definition.is_some());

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
                context.set_get_view_impl_result(&FullName::with_schema(schema, "v"), &definition);
            }
            context.set_get_search_path_result(&["main", "zeta", "alpha"].map(SchemaName::from));
            context.setup_maintenance_table(&FullName::with_schema("temp", "blocked"));
            context
                .set_get_view_impl_result(&FullName::with_schema("main", "blocked"), &definition);

            for (sql, expected) in [
                ("DROP VIEW V", FullName::with_schema("zeta", "v")),
                (
                    "DROP VIEW IF EXISTS ALPHA.V",
                    FullName::with_schema("alpha", "v"),
                ),
            ] {
                let statement = parse_statements(sql, Dialect::sqlite()).next().unwrap()?;
                let SemAst::DropView(drop) = SemAst::from_ast_node(
                    statement.node(),
                    &mut context,
                    &mut create_cache_context(),
                )?
                else {
                    unreachable!("DROP VIEW");
                };
                assert!(drop.applicable());
                assert_eq!(drop.removals(), &[expected]);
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
                let SemAst::DropView(drop) = SemAst::from_ast_node(
                    statement.node(),
                    &mut context,
                    &mut create_cache_context(),
                )?
                else {
                    unreachable!("DROP VIEW");
                };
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
                match drop.targets()[0].lookup() {
                    DropViewLookup::UnknownDatabase => assert!(sql.contains("absent_db.")),
                    DropViewLookup::WrongKind(name, Kind::Table) => {
                        assert_eq!(name, &FullName::with_schema("temp", "blocked"));
                    }
                    DropViewLookup::Missing => assert!(sql.ends_with("absent")),
                    lookup => panic!("unexpected lookup for {sql}: {lookup:?}"),
                }
                if !applies {
                    let clean = sqlite_schema(&["CREATE VIEW v AS SELECT 1 n"])?;
                    let clean = clean.apply_drop_view(&drop)?;
                    assert!(clean.problems().is_empty());
                    assert!(
                        clean
                            .get_view_impl(&FullName::with_schema("main", "v"))
                            .is_some()
                    );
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
    fn validate_dependencies(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut visited = self.removals.clone();
        let mut default_owners = Vec::new();
        let mut index = 0;
        while let Some(name) = visited.get(index) {
            let dependents = context.view_dependents(name);
            default_owners.extend(dependents.defaults);
            for view in dependents.queries {
                if !visited.contains(&view) {
                    visited.push(view);
                }
            }
            index += 1;
        }
        self.dependent_views = visited[self.removals.len()..].to_vec();
        if !self.behavior.is_cascade() {
            for owner in default_owners
                .iter()
                .filter(|owner| !visited.contains(owner))
            {
                if !self.dependent_views.contains(owner) {
                    self.dependent_views.push(owner.clone());
                }
            }
        }
        if self.behavior.is_cascade() {
            self.removals.extend(self.dependent_views.iter().cloned());
        } else {
            for name in &self.dependent_views {
                self.applicable = false;
                context.report_analysis_problem(AnalysisProblem::view(
                    &ViewProblem::drop_dependency(name),
                ))?;
            }
        }
        for name in &self.removals {
            let kind = match context.object_kind(name) {
                Some(Kind::MaterializedView) => ObjectKind::MATERIALIZED_VIEW,
                _ => ObjectKind::VIEW,
            };
            let member = OwnershipIdentity::named(kind, name);
            let Some(extension) = context.extension_membership(&member) else {
                continue;
            };
            if context.active_extension() == Some(extension) {
                continue;
            }
            if self.dependent_views.contains(name) {
                if self.applicable {
                    todo!("DROP VIEW cascade through an extension-owned dependent (#1197)");
                }
                continue;
            }
            self.applicable = false;
            self.blocking_members.push(name.clone());
            context.report_analysis_problem(AnalysisProblem::view(
                &ViewProblem::drop_extension_member(name),
            ))?;
        }
        if self.applicable
            && self.behavior.is_cascade()
            && default_owners
                .iter()
                .any(|owner| !self.removals.contains(owner))
        {
            todo!("DROP VIEW CASCADE removal of a surviving view's column default (#1197)");
        }
        if self.applicable {
            for name in &self.removals {
                if context.object_kind(name) == Some(Kind::MaterializedView)
                    && !context
                        .indexes_for_table(&TableName::from(name.clone()))
                        .is_empty()
                {
                    todo!(
                        "DROP VIEW CASCADE removal of an index on a dependent materialized view (#1197)"
                    );
                }
            }
        }
        Ok(())
    }
}
