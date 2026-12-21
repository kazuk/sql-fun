use crate::{
    ast::{self, ObjectKind},
    context::{
        ParseContext,
        dependency::{
            DependencyDropAnalysis, DependencyIdentity, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::FullName,
    sem::{
        AlterTable, AnalysisError, AnalysisProblem, CreateFunction, DropSequence, DropView,
        OverloadVariant, OwnershipIdentity, OwnershipLookup, SemScalarExpr, SourcePathWithSpan,
        TypeReference, ViewId, ViewLike, ownership::RequestedIdentity, traversal::SemanticVisitor,
    },
};
use std::sync::Arc;

/// PostgreSQL DROP FUNCTION and its resolved catalog targets.
#[derive(Debug, Clone)]
pub struct DropFunction {
    targets: Vec<OwnershipIdentity>,
    source: Option<SourcePathWithSpan>,
    cascade: bool,
    dependent_views: Vec<ViewId>,
    dependency_removals: Vec<DependencyRegistration>,
    applicable: bool,
}

impl DropFunction {
    pub(crate) fn analyze(
        ast: &ast::DropFunction,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut targets = Vec::new();
        let mut applicable = true;
        for target in ast.targets() {
            let request =
                RequestedIdentity::from_ast_object_target(target, ObjectKind::FUNCTION, context)?;
            let outcome = match request.resolve(context) {
                // A bare name searches functions only. An explicit signature
                // can instead identify a procedure and report a kind mismatch.
                OwnershipLookup::InvalidKind(identity) if target.argument_types().is_none() => {
                    OwnershipLookup::NotFound(identity)
                }
                outcome => outcome,
            };
            match outcome {
                OwnershipLookup::Resolved(identity) => {
                    let aggregate =
                        context
                            .routine_definitions(identity.name())
                            .iter()
                            .any(|definition| {
                                definition.catalog_aggregate()
                                    && definition.ownership_identity(identity.name()) == identity
                            });
                    if aggregate {
                        applicable = false;
                        context.report_analysis_problem(AnalysisProblem::ownership_target(
                            &OwnershipLookup::invalid_kind(&identity),
                        ))?;
                    } else if !targets.contains(&identity) {
                        targets.push(identity);
                    }
                }
                OwnershipLookup::NotFound(_) | OwnershipLookup::ArgumentTypeNotFound(_)
                    if ast.if_exists() => {}
                OwnershipLookup::NotFound(identity) => {
                    applicable = false;
                    context.report_analysis_problem(AnalysisProblem::function_not_found(
                        identity.name(),
                        &context.get_span().copied().unwrap_or_default(),
                    ))?;
                }
                problem => {
                    applicable = false;
                    context.report_analysis_problem(AnalysisProblem::ownership_target(&problem))?;
                }
            }
        }
        let cascade = ast.behavior() == ast::DropBehavior::Cascade;
        let dependent_views = if applicable && !cascade && !targets.is_empty() {
            dependent_views(context, &targets)?
        } else {
            Vec::new()
        };
        if !cascade
            && let Some(id) = dependent_views.first()
            && let Some((name, _)) = context.get_view_by_id(*id)
        {
            applicable = false;
            context
                .report_analysis_problem(AnalysisProblem::DropFunctionDependency(name.into()))?;
        }
        let mut statement = Self {
            targets,
            dependent_views,
            dependency_removals: Vec::new(),
            source: context.get_source_path_with_span().cloned(),
            cascade,
            applicable,
        };
        if applicable {
            statement.plan_registered_removals(context)?;
        }
        Ok(statement)
    }

    fn plan_registered_removals(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let roots: Vec<_> = self
            .targets
            .iter()
            .cloned()
            .map(|identity| DependencyIdentity::Routine(identity.into()))
            .collect();
        match DependencyDropAnalysis::default().resolve_all(context, &roots, self.cascade)? {
            Ok(removals) => {
                let cause = Arc::new(self.clone());
                let source =
                    DependencyRemovalSource::from_function_drop(&cause).with_dependents(&removals);
                for edge in &removals {
                    if !edge.supports_removal_in(context, source)?
                        || source.blocks_extension_removal(edge.dependent(), context)
                    {
                        return AnalysisError::raise_unexpected_input(
                            "unsupported DROP FUNCTION dependent removal",
                        );
                    }
                }
                self.dependent_views.extend(removals.iter().filter_map(
                    |edge| match edge.dependent() {
                        DependencyIdentity::View(id) => Some(*id),
                        _ => None,
                    },
                ));
                self.dependency_removals = removals;
            }
            Err(blocker) => {
                let Some(name) = blocker.diagnostic_name(context) else {
                    return AnalysisError::raise_unexpected_none("DROP FUNCTION dependent name");
                };
                self.applicable = false;
                context.report_analysis_problem(AnalysisProblem::DropFunctionDependency(name))?;
            }
        }
        Ok(())
    }
    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }

    /// Exact qualified function identities selected by the statement.
    pub fn targets(&self) -> &[OwnershipIdentity] {
        &self.targets
    }

    /// Location of the originating DROP FUNCTION statement, when supplied.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    /// Whether the statement requested CASCADE.
    pub const fn cascade(&self) -> bool {
        self.cascade
    }

    /// Views that block RESTRICT or will be removed by CASCADE.
    pub fn dependent_views(&self) -> &[ViewId] {
        &self.dependent_views
    }

    pub(crate) fn views_depending_on(
        context: &impl ParseContext,
        identity: &OwnershipIdentity,
    ) -> Result<Vec<ViewId>, AnalysisError> {
        dependent_views(context, std::slice::from_ref(identity))
    }

    /// Whether this statement can apply catalog changes.
    pub const fn applicable(&self) -> bool {
        self.applicable && !self.targets.is_empty()
    }
}

/// A deleted function definition and the semantic statement that removed it.
#[derive(Debug, Clone)]
pub struct FunctionTombstone {
    definition: CreateFunction,
    cause: Arc<DropFunction>,
}

impl FunctionTombstone {
    pub(crate) fn new(definition: CreateFunction, cause: &Arc<DropFunction>) -> Self {
        Self {
            definition,
            cause: Arc::clone(cause),
        }
    }

    /// The former effective declaration.
    pub const fn definition(&self) -> &CreateFunction {
        &self.definition
    }

    /// The DROP statement shared with the other deletions it caused.
    pub fn cause(&self) -> &DropFunction {
        &self.cause
    }
}

/// The semantic statement responsible for removing a view.
#[derive(Debug, Clone)]
pub enum ViewDropCause {
    /// A DROP FUNCTION cascade.
    Function(Arc<DropFunction>),
    /// A DROP VIEW or DROP MATERIALIZED VIEW statement.
    View(Arc<DropView>),
    /// A registered removal propagated from DROP SEQUENCE.
    Sequence(Arc<DropSequence>),
    /// A registered removal propagated from ALTER TABLE.
    AlterTable(Arc<AlterTable>),
    /// A foreign table column removed by ALTER.
    AlterForeignTable(Option<SourcePathWithSpan>),
    /// A DROP COLLATION cascade.
    Collation,
    /// A DROP OPERATOR CLASS cascade.
    OperatorClass,
    /// A DROP OPERATOR FAMILY cascade.
    OperatorFamily,
    /// A registered removal propagated from DROP EVENT TRIGGER.
    EventTrigger,
    /// A DROP PROCEDURE cascade.
    Procedure,
    /// A DROP CAST cascade.
    Cast,
    /// A DROP OPERATOR cascade.
    Operator,
    /// A registered removal propagated from DROP TYPE or DROP DOMAIN.
    Type,
    /// A registered removal propagated from DROP TABLE.
    Table(Option<SourcePathWithSpan>),
    /// A registered removal propagated from DROP EXTENSION.
    Extension(Option<SourcePathWithSpan>),
    /// A registered removal propagated from DROP INDEX.
    Index(Option<SourcePathWithSpan>),
    /// A registered removal propagated from DROP SCHEMA.
    Schema(Option<SourcePathWithSpan>),
}

impl ViewDropCause {
    pub(crate) fn alter_foreign_table(source: Option<&SourcePathWithSpan>) -> Self {
        Self::AlterForeignTable(source.cloned())
    }
    pub(crate) const fn procedure() -> Self {
        Self::Procedure
    }

    pub(crate) fn alter_table(statement: &AlterTable) -> Self {
        Self::AlterTable(Arc::new(statement.clone()))
    }

    pub(crate) fn view(statement: &Arc<DropView>) -> Self {
        Self::View(Arc::clone(statement))
    }

    /// The ALTER TABLE statement that propagated this removal.
    pub fn as_alter_table(&self) -> Option<&AlterTable> {
        if let Self::AlterTable(statement) = self {
            Some(statement)
        } else {
            None
        }
    }
}

/// A deleted view definition and its deletion provenance.
#[derive(Debug, Clone)]
pub struct ViewTombstone {
    definition: ViewLike,
    cause: ViewDropCause,
}

impl ViewTombstone {
    pub(crate) const fn for_operator_drop(definition: ViewLike) -> Self {
        Self {
            definition,
            cause: ViewDropCause::Operator,
        }
    }

    pub(crate) const fn for_registered_drop(definition: ViewLike, cause: ViewDropCause) -> Self {
        Self { definition, cause }
    }

    /// The former effective view declaration.
    pub const fn definition(&self) -> &ViewLike {
        &self.definition
    }

    /// The semantic DROP statement that removed the view.
    pub const fn cause(&self) -> &ViewDropCause {
        &self.cause
    }
}

fn dependent_views(
    context: &impl ParseContext,
    targets: &[OwnershipIdentity],
) -> Result<Vec<ViewId>, AnalysisError> {
    // TODO(#1185): Extend dependency traversal and removal to non-view objects.
    let names = context.relation_names();
    let mut removed = std::collections::HashSet::new();
    let mut views = Vec::new();
    loop {
        let previous_count = removed.len();
        for name in &names {
            let Some(view) = context.get_view_impl(name) else {
                continue;
            };
            if removed.contains(&view.id()) {
                continue;
            }
            let mut probe = ViewDependencyProbe {
                context,
                targets,
                removed: &removed,
                found: false,
            };
            view.query().visit(&mut probe)?;
            if probe.found {
                removed.insert(view.id());
                views.push(view.id());
            }
        }
        if previous_count == removed.len() {
            break;
        }
    }
    Ok(views)
}

struct ViewDependencyProbe<'a, C> {
    context: &'a C,
    targets: &'a [OwnershipIdentity],
    removed: &'a std::collections::HashSet<ViewId>,
    found: bool,
}

impl<C: ParseContext> SemanticVisitor for ViewDependencyProbe<'_, C> {
    fn view_identity(&mut self, id: ViewId) {
        self.found |= self.removed.contains(&id);
    }

    fn relation_identity(&mut self, name: &FullName) {
        if let Some(view) = self.context.get_view_impl(name) {
            self.found |= self.removed.contains(&view.id());
        }
    }

    fn schema_type(&mut self, reference: &TypeReference) -> Result<(), AnalysisError> {
        if let Some(name) = reference.effective_name(self.context) {
            self.relation_identity(name);
        }
        Ok(())
    }

    fn expression(&mut self, expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        if let Some(name) = expression.function_dependency()
            && let Some(call) = expression.as_function_call()
            && let Some(overload) = call.overload()
        {
            self.function_overload(name, overload);
        }
        Ok(())
    }

    fn function_overload(&mut self, name: &FullName, overload: &OverloadVariant) {
        let arguments = overload.declaration_arguments();
        self.found |= self.targets.iter().any(|identity| {
            identity.name() == name
                && identity.arguments().is_some_and(|declared| {
                    self.context.same_catalog_signature(declared, &arguments)
                })
        });
    }
}
