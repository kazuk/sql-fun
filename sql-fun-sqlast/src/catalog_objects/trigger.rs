//! Installed triggers.
use crate::{
    context::{BaseParseContext, ParseContext},
    names::{FullName, TableName},
    sem::{
        ActivationMode, AnalysisError, ColumnDrop, ColumnRename, CreateTrigger, PartitionChild,
        SemScalarExpr, SemanticVisitor, SemanticVisitorMut, SourcePathWithSpan, TriggerBody,
        TriggerConstraint, TriggerDependencies, TriggerEvent, TriggerGranularity, TriggerIdentity,
        TriggerRelation, TriggerTiming, TriggerTransition, ViewId,
    },
};

/// A trigger installed on a relation.
#[derive(Debug, Clone)]
pub struct Trigger {
    definition: CreateTrigger,
}

impl Trigger {
    pub(crate) fn from_definition(
        definition: &CreateTrigger,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            definition: definition.clone(),
        }
    }

    /// Direct parent of this partition trigger.
    #[must_use]
    pub const fn partition_parent(&self) -> Option<&TriggerIdentity> {
        self.definition.partition_parent()
    }

    pub(crate) fn clone_for_partition(&self, child: PartitionChild) -> Self {
        Self {
            definition: self.definition.clone_for_partition(child),
        }
    }

    /// Effective PostgreSQL activation state.
    #[must_use]
    pub const fn activation(&self) -> ActivationMode {
        self.definition.activation()
    }

    pub(crate) const fn set_activation(&mut self, mode: ActivationMode) {
        self.definition.set_activation(mode)
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.definition.visit_references(visitor)
    }

    pub(crate) fn visit_program_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.definition.visit_program_references(visitor)
    }

    pub(crate) fn drop_event_depends_on(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        self.definition.drop_event_depends_on(context, change)
    }

    pub(crate) fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.definition.walk_column_dependencies(visitor)
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.definition.rename_column(rename)
    }

    pub(crate) fn rename_column_with(
        &mut self,
        rename: &ColumnRename,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.definition.rename_column_with(rename, visitor)
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.definition.rename_relation(old, new)
    }

    /// Resolved dependencies retained without re-running lookup.
    #[must_use]
    pub const fn dependencies(&self) -> &TriggerDependencies {
        self.definition.dependencies()
    }

    /// Source statement location, when supplied by the caller.
    #[must_use]
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.definition.source()
    }

    /// Exact named registration identity.
    #[must_use]
    pub const fn identity(&self) -> &TriggerIdentity {
        self.definition.identity()
    }

    pub(crate) const fn target_binding(&self) -> Option<&TriggerRelation> {
        self.definition.target_binding()
    }

    /// Bound view that owns the trigger, when applicable.
    #[must_use]
    pub const fn view_target(&self) -> Option<ViewId> {
        self.definition.view_target()
    }

    /// Current catalog name of the owning relation.
    #[must_use]
    pub fn target<'a>(
        &'a self,
        context: &'a (impl BaseParseContext + ?Sized),
    ) -> Option<&'a FullName> {
        self.definition.target(context)
    }

    /// Trigger firing time.
    #[must_use]
    pub const fn timing(&self) -> TriggerTiming {
        self.definition.timing()
    }

    /// Trigger granularity.
    #[must_use]
    pub const fn granularity(&self) -> TriggerGranularity {
        self.definition.granularity()
    }

    /// Resolved events.
    #[must_use]
    pub fn events(&self) -> &[TriggerEvent] {
        self.definition.events()
    }

    /// Analyzed WHEN expression.
    #[must_use]
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.definition.predicate()
    }

    /// Constraint options.
    #[must_use]
    pub const fn constraint(&self) -> Option<&TriggerConstraint> {
        self.definition.constraint()
    }

    /// Transition table bindings.
    #[must_use]
    pub fn transitions(&self) -> &[TriggerTransition] {
        self.definition.transitions()
    }

    /// Analyzed function or command body.
    #[must_use]
    pub const fn body(&self) -> &TriggerBody {
        self.definition.body()
    }

    /// Whether this statement requests replacement.
    #[must_use]
    pub const fn replaces(&self) -> bool {
        self.definition.replaces()
    }

    /// Whether an existing identity is retained.
    #[must_use]
    pub const fn if_not_exists(&self) -> bool {
        self.definition.if_not_exists()
    }

    /// Whether this is a SQLite TEMP trigger.
    #[must_use]
    pub const fn temporary(&self) -> bool {
        self.definition.temporary()
    }
}
