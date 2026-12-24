use std::sync::Arc;

use crate::sem::create_trigger::TriggerRelation;
use crate::{
    ast::Dialect,
    context::{
        BaseParseContext, SchemaFileContext,
        dependency::{CatalogDependent, DependencyIdentity, DependencyRemovalSource},
    },
    names::FullName,
    sem::{
        ActivationMode, AnalysisError, CreateTrigger, IndexId, TableId, TriggerIdentity,
        TriggerReferences,
    },
};

#[derive(Debug)]
pub(super) struct DependentTrigger(Arc<TriggerIdentity>);

impl DependentTrigger {
    pub(super) const fn new(identity: Arc<TriggerIdentity>) -> Self {
        Self(identity)
    }
}

impl CatalogDependent for DependentTrigger {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_dependent_trigger(&self.0)
    }
}

/// Scope of a catalog inventory request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerInventoryScope {
    /// Retrieve all direct members.
    Complete,
    /// Retrieve non-internal members without requiring internal facts.
    NonInternal,
}

impl TriggerInventoryScope {
    /// Request a complete direct inventory.
    pub const fn complete() -> Self {
        Self::Complete
    }

    /// Request an inventory complete for non-internal members.
    pub const fn non_internal() -> Self {
        Self::NonInternal
    }

    /// Whether the request requires internal trigger facts.
    pub const fn includes_internal(self) -> bool {
        matches!(self, Self::Complete)
    }
}

/// Function of a constraint-generated PostgreSQL trigger.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InternalTriggerRole {
    /// Check an inserted referencing row.
    CheckInsert,
    /// Check an updated referencing row.
    CheckUpdate,
    /// Apply the referenced row deletion action.
    ActionDelete,
    /// Apply the referenced row update action.
    ActionUpdate,
    /// Recheck a deferrable key.
    Recheck,
}

/// Catalog key for a constraint that generates internal triggers.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum InternalTriggerGenerator {
    /// Table and catalog constraint name.
    Constraint(TableId, String),
    /// Table and stable slot of an unnamed inline foreign key.
    InlineForeignKey(TableId, usize),
    /// Backing index of a deferrable key.
    Index(IndexId),
}

impl InternalTriggerGenerator {
    pub(super) fn foreign_key(identity: &DependencyIdentity) -> Option<Self> {
        match identity {
            DependencyIdentity::Constraint(table, name) => {
                Some(Self::Constraint(*table, name.clone()))
            }
            DependencyIdentity::InlineForeignKey(table, slot) => {
                Some(Self::InlineForeignKey(*table, *slot))
            }
            _ => None,
        }
    }
}

/// Logical identity independent of the server-assigned trigger name.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct InternalTriggerIdentity {
    owner: TableId,
    generator: InternalTriggerGenerator,
    role: InternalTriggerRole,
}

impl InternalTriggerIdentity {
    pub(super) fn new(
        owner: TableId,
        generator: &InternalTriggerGenerator,
        role: InternalTriggerRole,
    ) -> Self {
        Self {
            owner,
            generator: generator.clone(),
            role,
        }
    }

    /// Table on which this trigger fires.
    pub const fn owner(&self) -> TableId {
        self.owner
    }

    /// Foreign key or backing index responsible for the trigger.
    pub const fn generator(&self) -> &InternalTriggerGenerator {
        &self.generator
    }

    /// Distinguishes members even for a self-referencing foreign key.
    pub const fn role(&self) -> InternalTriggerRole {
        self.role
    }
}

/// One member of a relation's trigger inventory.
#[derive(Clone, Debug)]
pub enum TriggerInventoryMember {
    /// A named trigger and its catalog classification.
    Named(TriggerIdentity, bool),
    /// A constraint-generated member and its effective mode.
    Generated(InternalTriggerIdentity, ActivationMode),
}

impl TriggerInventoryMember {
    /// Bind an identity to its catalog classification.
    pub fn new(identity: &TriggerIdentity, internal: bool) -> Self {
        Self::Named(identity.clone(), internal)
    }

    /// Whether PostgreSQL classifies this trigger as internal.
    pub const fn is_internal(&self) -> bool {
        matches!(self, Self::Generated(..) | Self::Named(_, true))
    }
}

/// Read analyzed triggers and effective cancellations through context layers.
pub trait TriggerInfoRead {
    /// Direct trigger identities and internal classification for activation.
    /// When internal triggers are requested, return complete membership.
    fn relation_activation_triggers(
        &self,
        _relation: &FullName,
        _scope: TriggerInventoryScope,
    ) -> Vec<TriggerInventoryMember> {
        Vec::new()
    }

    /// Effective activation of a generated member in this layer.
    fn internal_trigger_mode(&self, _identity: &InternalTriggerIdentity) -> ActivationMode {
        ActivationMode::Ordinary
    }

    /// Resolve a name retained in the static catalog.
    fn named_activation_trigger(&self, identity: &TriggerIdentity) -> Option<TriggerIdentity> {
        self.trigger(identity).map(|_| identity.clone())
    }

    /// Trigger clones affected by recursive activation.
    fn partition_trigger_clones(&self, _identity: &TriggerIdentity) -> Vec<TriggerIdentity> {
        todo!("catalog retrieval of PostgreSQL partition trigger clones (#546)")
    }

    /// Whether effective lookup stopped at an explicit trigger cancellation.
    /// Missing definitions without a cancellation return false.
    fn trigger_is_cancelled(&self, _identity: &TriggerIdentity) -> bool {
        false
    }

    /// Read an already-bound identity, including cancellation.
    fn trigger_entry(&self, identity: &TriggerIdentity) -> Option<Option<&CreateTrigger>> {
        if self.trigger_is_cancelled(identity) {
            Some(None)
        } else {
            self.trigger(identity).map(Some)
        }
    }

    /// Look up an exact trigger identity in the effective context layer.
    fn trigger(&self, identity: &TriggerIdentity) -> Option<&CreateTrigger>;
}

/// Explicit definition and target-link operations selected by trigger DDL.
pub trait TriggerInfoWrite: Sized {
    /// Register a completed definition in this layer. Ownership is decided by DDL application.
    fn register_trigger(self, trigger: &CreateTrigger) -> Result<Self, AnalysisError>;
    /// Associate the supplied name with the exact target in this layer.
    fn associate_trigger(self, target: &FullName, name: &FullName) -> Result<Self, AnalysisError>;

    /// Mask a trigger identity in this layer, stopping inherited lookup.
    /// DDL separately selects the matching target-link update.
    fn cancel_trigger(self, identity: &TriggerIdentity) -> Result<Self, AnalysisError>;
    /// Remove an explicitly selected trigger reference from a current-layer target clone.
    fn dissociate_trigger(self, target: &FullName, name: &FullName) -> Result<Self, AnalysisError>;
}

pub(crate) fn bind_trigger_relation(
    name: &FullName,
    context: &impl BaseParseContext,
) -> TriggerRelation {
    if let Some(table) = context.get_table_impl(name) {
        TriggerRelation::Table(table.id())
    } else if let Some(table) = context.foreign_table(name) {
        TriggerRelation::ForeignTable(table.id())
    } else if let Some(view) = context.get_view_impl(name) {
        TriggerRelation::View(view.id())
    } else {
        TriggerRelation::Named(name.clone())
    }
}

pub(crate) fn trigger_relation_name<'a>(
    relation: &'a TriggerRelation,
    context: &'a (impl BaseParseContext + ?Sized),
) -> Option<&'a FullName> {
    match relation {
        TriggerRelation::Named(name) => Some(name),
        TriggerRelation::Table(id) => Some(context.get_table_by_id(*id)?.0),
        TriggerRelation::ForeignTable(id) => Some(context.foreign_table_by_id(*id)?.name()),
        TriggerRelation::View(id) => Some(context.get_view_by_id(*id)?.0),
    }
}

impl TriggerIdentity {
    pub(crate) fn bind_in_catalog(self, catalog: &impl BaseParseContext) -> Self {
        let Some(name) = self.relation() else {
            return self;
        };
        let relation = bind_trigger_relation(name, catalog);
        self.with_bound_relation(relation)
    }

    pub(crate) fn current_relation<'a>(
        &'a self,
        catalog: &'a impl BaseParseContext,
    ) -> Option<&'a FullName> {
        trigger_relation_name(self.bound_relation()?, catalog)
    }
}

impl TriggerReferences {
    /// Resolve each reference through the effective context, using its dialect namespace.
    pub fn resolve<'a>(
        &self,
        context: &'a (impl BaseParseContext + ?Sized),
        target: &FullName,
    ) -> Vec<&'a CreateTrigger> {
        let sqlite = Dialect::from(context.metadata()) == Dialect::sqlite();
        let mut definitions = Vec::new();
        for name in self.names() {
            let identity = if sqlite {
                TriggerIdentity::sqlite(name)
            } else {
                TriggerIdentity::postgres(target, name)
            };
            if let Some(definition) = context.trigger(&identity) {
                definitions.push(definition);
            }
        }
        definitions
    }
}
