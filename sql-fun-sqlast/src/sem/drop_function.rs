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

/// PostgreSQL DROP FUNCTION or DROP PROCEDURE and its resolved catalog targets.
#[derive(Debug, Clone)]
pub struct DropFunction {
    procedure: bool,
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
        if ast.procedure() {
            return Self::analyze_procedure(ast, context);
        }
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
        let dependent_views = if applicable && !targets.is_empty() {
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
        let dependency_removals = if applicable {
            DependencyDropAnalysis::resolve_view_column_cascade(context, &dependent_views)?
        } else {
            Vec::new()
        };
        Ok(Self {
            procedure: false,
            targets,
            dependent_views,
            dependency_removals,
            source: context.get_source_path_with_span().cloned(),
            cascade,
            applicable,
        })
    }

    /// Whether the originating statement targets procedures.
    pub const fn is_procedure(&self) -> bool {
        self.procedure
    }

    fn analyze_procedure(
        ast: &ast::DropFunction,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            procedure: true,
            targets: Vec::new(),
            source: context.get_source_path_with_span().cloned(),
            cascade: ast.behavior() == ast::DropBehavior::Cascade,
            dependent_views: Vec::new(),
            dependency_removals: Vec::new(),
            applicable: true,
        };
        for target in ast.targets() {
            let request =
                RequestedIdentity::from_ast_object_target(target, ObjectKind::PROCEDURE, context)?;
            match request.resolve_procedure(target, context) {
                OwnershipLookup::Resolved(identity) => {
                    if !statement.targets.contains(&identity) {
                        statement.targets.push(identity);
                    }
                }
                OwnershipLookup::NotFound(_) | OwnershipLookup::ArgumentTypeNotFound(_)
                    if ast.if_exists() => {}
                problem => {
                    statement.applicable = false;
                    context.report_analysis_problem(AnalysisProblem::ownership_target(&problem))?;
                }
            }
        }
        if statement.applicable && !statement.targets.is_empty() {
            statement.plan_procedure_removal(context)?;
        }
        Ok(statement)
    }

    fn plan_procedure_removal(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let roots: Vec<_> = self
            .targets
            .iter()
            .cloned()
            .map(|id| DependencyIdentity::routine(&id.into()))
            .collect();
        let cause = Arc::new(self.clone());
        let source = DependencyRemovalSource::from_function_drop(&cause);
        if let Ok(edges) =
            DependencyDropAnalysis::default().resolve_all(context, &roots, self.cascade)?
            && source.blocking_removal(context, &edges)?.is_none()
        {
            self.dependency_removals = edges;
            return Ok(());
        }
        self.applicable = false;
        context.report_analysis_problem(AnalysisProblem::drop_procedure_dependency())
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }

    /// Exact qualified routine identities selected by the statement.
    pub fn targets(&self) -> &[OwnershipIdentity] {
        &self.targets
    }

    /// Location of the originating routine drop statement, when supplied.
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

/// A deleted routine definition and the semantic statement that removed it.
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
    /// A DROP COLLATION cascade.
    Collation,
    /// A registered removal propagated from DROP EVENT TRIGGER.
    EventTrigger,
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
}

impl ViewDropCause {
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
    pub(crate) fn for_function_drop(definition: ViewLike, cause: &Arc<DropFunction>) -> Self {
        Self {
            definition,
            cause: ViewDropCause::Function(Arc::clone(cause)),
        }
    }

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
