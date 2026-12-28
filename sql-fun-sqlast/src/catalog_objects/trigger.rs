//! Installed triggers.
use crate::{
    context::{BaseParseContext, ParseContext, trigger_relation_name},
    names::{FullName, TableName},
    sem::{
        ActivationMode, AnalysisError, ColumnDrop, ColumnRename, ColumnRenamer, CreateTrigger,
        PartitionChild, RelationRenamer, SemScalarExpr, SemanticVisitor, SemanticVisitorMut,
        SourcePathWithSpan, TriggerBody, TriggerConstraint, TriggerDependencies, TriggerEvent,
        TriggerGranularity, TriggerIdentity, TriggerRelation, TriggerTiming, TriggerTransition,
        ViewId, visit_trigger_program_references, visit_trigger_references,
    },
};

/// A trigger installed on a relation.
#[derive(Debug, Clone)]
pub struct Trigger {
    partition_parent: Option<TriggerIdentity>,
    activation: ActivationMode,
    identity: TriggerIdentity,
    sqlite_target: Option<TriggerRelation>,
    timing: TriggerTiming,
    granularity: TriggerGranularity,
    events: Vec<TriggerEvent>,
    predicate: Option<SemScalarExpr>,
    constraint: Option<TriggerConstraint>,
    transitions: Vec<TriggerTransition>,
    body: TriggerBody,
    replace: bool,
    if_not_exists: bool,
    temporary: bool,
    dependencies: TriggerDependencies,
    source: Option<SourcePathWithSpan>,
}

impl Trigger {
    pub(crate) fn from_definition(
        definition: &CreateTrigger,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            partition_parent: None,
            activation: ActivationMode::default(),
            identity: definition.identity().clone(),
            sqlite_target: definition.sqlite_target().cloned(),
            timing: definition.timing(),
            granularity: definition.granularity(),
            events: definition.events().to_vec(),
            predicate: definition.predicate().cloned(),
            constraint: definition.constraint().cloned(),
            transitions: definition.transitions().to_vec(),
            body: definition.body().clone(),
            replace: definition.replaces(),
            if_not_exists: definition.if_not_exists(),
            temporary: definition.temporary(),
            dependencies: definition.dependencies().clone(),
            source: definition.source().cloned(),
        }
    }

    /// Direct parent of this partition trigger.
    #[must_use]
    pub const fn partition_parent(&self) -> Option<&TriggerIdentity> {
        self.partition_parent.as_ref()
    }
    pub(crate) fn clone_for_partition(&self, child: PartitionChild) -> Self {
        let mut copy = self.clone();
        copy.partition_parent = Some(self.identity.clone());
        copy.identity = self.identity.clone().with_bound_relation(match child {
            PartitionChild::Table(id) => TriggerRelation::Table(id),
            PartitionChild::ForeignTable(id) => TriggerRelation::ForeignTable(id),
        });
        copy
    }
    /// Effective PostgreSQL activation state.
    #[must_use]
    pub const fn activation(&self) -> ActivationMode {
        self.activation
    }

    pub(crate) const fn set_activation(&mut self, mode: ActivationMode) {
        self.activation = mode;
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        visit_trigger_references(
            self.target_binding(),
            self.constraint(),
            self.events(),
            self.predicate(),
            self.body(),
            visitor,
        )
    }

    pub(crate) fn visit_program_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        visit_trigger_program_references(self.predicate(), self.body(), visitor)
    }

    pub(crate) fn drop_event_depends_on(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        self.target(context) == Some(change.table().full_name())
            && self
                .events
                .iter()
                .any(|event| event.drop_depends_on(context, change))
    }
    pub(crate) fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        if let Some(predicate) = &mut self.predicate {
            predicate.walk(visitor)?;
        }
        self.body.rename_relation(visitor)
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.rename_column_with(rename, &mut ColumnRenamer::new(rename))
    }
    pub(crate) fn rename_column_with(
        &mut self,
        rename: &ColumnRename,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        if self
            .target_binding()
            .is_some_and(|target| target.matches_rename(rename))
        {
            for event in &mut self.events {
                event.rename_column(rename);
            }
        }
        self.walk_column_dependencies(visitor)
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        let mut visitor = RelationRenamer::new(old, new);
        if let Some(predicate) = &mut self.predicate {
            predicate.walk(&mut visitor)?;
        }
        self.body.rename_relation(&mut visitor)?;
        self.dependencies
            .rename_relation(old.full_name(), new.full_name());
        Ok(())
    }

    /// Resolved dependencies retained without re-running lookup.
    #[must_use]
    pub const fn dependencies(&self) -> &TriggerDependencies {
        &self.dependencies
    }
    /// Source statement location, when supplied by the caller.
    #[must_use]
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
    /// Exact named registration identity.
    #[must_use]
    pub const fn identity(&self) -> &TriggerIdentity {
        &self.identity
    }
    pub(crate) const fn target_binding(&self) -> Option<&TriggerRelation> {
        if let Some(target) = &self.sqlite_target {
            Some(target)
        } else {
            self.identity.bound_relation()
        }
    }

    /// Bound view that owns the trigger, when applicable.
    #[must_use]
    pub const fn view_target(&self) -> Option<ViewId> {
        if let Some(TriggerRelation::View(id)) = self.target_binding() {
            Some(*id)
        } else {
            None
        }
    }

    /// Current catalog name of the owning relation.
    #[must_use]
    pub fn target<'a>(
        &'a self,
        context: &'a (impl BaseParseContext + ?Sized),
    ) -> Option<&'a FullName> {
        trigger_relation_name(self.target_binding()?, context)
    }
    /// Trigger firing time.
    #[must_use]
    pub const fn timing(&self) -> TriggerTiming {
        self.timing
    }
    /// Trigger granularity.
    #[must_use]
    pub const fn granularity(&self) -> TriggerGranularity {
        self.granularity
    }
    /// Resolved events.
    #[must_use]
    pub fn events(&self) -> &[TriggerEvent] {
        &self.events
    }
    /// Analyzed WHEN expression.
    #[must_use]
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.predicate.as_ref()
    }
    /// Constraint options.
    #[must_use]
    pub const fn constraint(&self) -> Option<&TriggerConstraint> {
        self.constraint.as_ref()
    }
    /// Transition table bindings.
    #[must_use]
    pub fn transitions(&self) -> &[TriggerTransition] {
        &self.transitions
    }
    /// Analyzed function or command body.
    #[must_use]
    pub const fn body(&self) -> &TriggerBody {
        &self.body
    }
    /// Whether this statement requests replacement.
    #[must_use]
    pub const fn replaces(&self) -> bool {
        self.replace
    }
    /// Whether an existing identity is retained.
    #[must_use]
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    /// Whether this is a SQLite TEMP trigger.
    #[must_use]
    pub const fn temporary(&self) -> bool {
        self.temporary
    }
}
