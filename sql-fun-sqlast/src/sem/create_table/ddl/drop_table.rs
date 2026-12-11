use ::sql_fun_core::analysis_problem::DropTableProblem;

use crate::{
    ast::{self, ObjectKind},
    context::{
        ParseContext, TypeId,
        dependency::{
            DependencyDropAnalysis, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::{CatalogName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, DropTable, OwnershipIdentity, SourcePathWithSpan, TableId,
        TypeReference,
        search_path::{expand_relation_search_path, postgres_database},
    },
};

#[derive(Clone, Debug)]
pub(crate) struct PostgresDropTable {
    source: Option<SourcePathWithSpan>,
    targets: Vec<Result<TableId, LookupFailure>>,
    application: Option<TableDropApplication>,
}

#[derive(Clone, Debug)]
pub(crate) struct TableDropApplication {
    tables: Vec<(TableId, TypeId)>,
    indexes: Vec<FullName>,
    dependents: Vec<DependencyRegistration>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum LookupFailure {
    Missing,
    WrongKind,
    CrossDatabase,
    ExtensionMember,
}

impl LookupFailure {
    fn problem(self, name: &TableName, if_exists: bool) -> Option<AnalysisProblem> {
        let qualified = name.full_name();
        let problem = match self {
            Self::Missing if if_exists => return None,
            Self::Missing => return Some(AnalysisProblem::table_not_found(name)),
            Self::WrongKind => DropTableProblem::WrongKind(qualified.into()),
            Self::CrossDatabase => DropTableProblem::CrossDatabase(qualified.into()),
            Self::ExtensionMember => DropTableProblem::ExtensionMember(qualified.into()),
        };
        Some(AnalysisProblem::DropTable(problem))
    }
}

impl PostgresDropTable {
    pub(crate) const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) fn roots(&self) -> impl Iterator<Item = TableId> + '_ {
        self.targets
            .iter()
            .enumerate()
            .filter_map(|(index, target)| {
                let id = (*target).ok()?;
                if self.targets[..index].contains(&Ok(id)) {
                    None
                } else {
                    Some(id)
                }
            })
    }

    pub(crate) const fn application(&self) -> Option<&TableDropApplication> {
        self.application.as_ref()
    }
}

impl DropTable {
    pub(crate) fn analyze_postgres(
        ast: &ast::DropTable,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut names = Vec::new();
        let mut targets = Vec::new();
        let mut applicable = true;
        for name in ast.names() {
            let name = TableName::from(FullName::from_ast_name(name)?);
            let target = resolve_target(name.full_name(), context);
            if let Err(failure) = target
                && let Some(problem) = failure.problem(&name, ast.if_exists())
            {
                applicable = false;
                context.report_analysis_problem(problem)?;
            }
            names.push(name);
            targets.push(target);
        }
        let mut statement = Self {
            plan: Some(PostgresDropTable {
                source: context.get_source_path_with_span().cloned(),
                targets,
                application: None,
            }),
            if_exists: ast.if_exists(),
            table_names: names,
            cascade: ast.cascade(),
        };
        if applicable {
            let plan = statement.plan.as_ref().expect("PostgreSQL plan");
            let removals = statement.plan_dependencies(plan, context)?;
            statement
                .plan
                .as_mut()
                .expect("PostgreSQL plan")
                .application = removals;
        }
        Ok(statement)
    }

    fn plan_dependencies(
        &self,
        plan: &PostgresDropTable,
        context: &mut impl ParseContext,
    ) -> Result<Option<TableDropApplication>, AnalysisError> {
        let mut application = TableDropApplication::for_tables(plan.roots(), context)?;
        let roots = application.dependency_roots();
        let removals =
            match DependencyDropAnalysis::default().resolve_all(context, &roots, self.cascade) {
                Ok(removals) => removals,
                Err(blocker) => {
                    let name = diagnostic_name(&blocker, context)?;
                    context.report_analysis_problem(AnalysisProblem::DropTable(
                        DropTableProblem::Dependency(name),
                    ))?;
                    return Ok(None);
                }
            };
        let source = DependencyRemovalSource::from_table_drop(self).with_dependents(&removals);
        if let Some(edge) = removals
            .iter()
            .find(|edge| !supports_removal(edge, context, source))
        {
            let name = diagnostic_name(edge.dependent(), context)?;
            context.report_analysis_problem(AnalysisProblem::DropTable(
                DropTableProblem::UnsupportedCascade(name),
            ))?;
            return Ok(None);
        }
        application.dependents = removals;
        Ok(Some(application))
    }
}

impl TableDropApplication {
    pub(crate) fn tables(&self) -> &[(TableId, TypeId)] {
        &self.tables
    }

    pub(crate) fn indexes(&self) -> &[FullName] {
        &self.indexes
    }

    pub(crate) fn dependents(&self) -> &[DependencyRegistration] {
        &self.dependents
    }

    fn for_tables(
        ids: impl Iterator<Item = TableId>,
        context: &impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut tables = Vec::new();
        let mut indexes = Vec::new();
        for id in ids {
            let root = DependencyIdentity::Table(id);
            let row = context
                .registered_dependents(&root)
                .iter()
                .find_map(|edge| match edge.dependent() {
                    DependencyIdentity::Type(TypeReference::Bound(bound))
                        if edge.kind() == DependencyKind::Internal =>
                    {
                        Some(bound.id())
                    }
                    _ => None,
                });
            let row = row.ok_or_else(|| {
                AnalysisError::unexpected_input_error("bound table is missing its row type")
            })?;
            tables.push((id, row));
            indexes.extend(
                context
                    .indexes_for_table_id(id)
                    .into_iter()
                    .map(|index| index.name().clone()),
            );
        }
        Ok(Self {
            tables,
            indexes,
            dependents: Vec::new(),
        })
    }

    fn dependency_roots(&self) -> Vec<DependencyIdentity> {
        // A supporting index provides a root for its incoming foreign keys.
        self.tables
            .iter()
            .map(|(id, _)| DependencyIdentity::Table(*id))
            .chain(self.indexes.iter().cloned().map(DependencyIdentity::Index))
            .collect()
    }
}

fn supports_removal(
    edge: &DependencyRegistration,
    context: &impl ParseContext,
    source: DependencyRemovalSource<'_>,
) -> bool {
    if let DependencyIdentity::View(id) = edge.dependent()
        && let Some((name, view)) = context.get_view_by_id(*id)
    {
        let kind = if view.is_materialized() {
            ObjectKind::MATERIALIZED_VIEW
        } else {
            ObjectKind::VIEW
        };
        let member = OwnershipIdentity::named(kind, name);
        if let Some(extension) = context.extension_membership(&member)
            && context.active_extension() != Some(extension)
        {
            return false;
        }
    }
    edge.supports_removal(source)
}

fn diagnostic_name(
    identity: &DependencyIdentity,
    context: &impl ParseContext,
) -> Result<::sql_fun_core::analysis_problem::FullName, AnalysisError> {
    identity
        .diagnostic_name(context)
        .map(Into::into)
        .ok_or_else(|| AnalysisError::unexpected_input_error("unnamed dependency on dropped table"))
}

fn resolve_target(name: &FullName, context: &impl ParseContext) -> Result<TableId, LookupFailure> {
    if postgres_database(name.catalog().map(CatalogName::as_str), context).is_err() {
        return Err(LookupFailure::CrossDatabase);
    }
    let local = FullName::new(&None, &name.schema().cloned(), name.name());
    expand_relation_search_path(context, &local, |key| {
        if let Some(table) = context.get_table_impl(key) {
            let member = OwnershipIdentity::named(ObjectKind::TABLE, key);
            if let Some(extension) = context.extension_membership(&member)
                && context.active_extension() != Some(extension)
            {
                return Some(Err(LookupFailure::ExtensionMember));
            }
            return Some(Ok(table.id()));
        }
        context
            .object_kind(key)
            .map(|_| Err(LookupFailure::WrongKind))
    })
    .unwrap_or(Err(LookupFailure::Missing))
}
