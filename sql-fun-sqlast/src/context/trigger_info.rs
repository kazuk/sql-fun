#[cfg(test)]
use crate::context::TriggerCatalog;
use crate::{
    context::{DeletedCatalogBinding, FrozenCatalogAccess, TriggerBinding, TriggerId},
    names::ConstraintName,
};
use std::sync::Arc;

use crate::{
    catalog_objects::Trigger,
    context::{
        BaseParseContext, SchemaFileContext,
        dependency::{CatalogDependent, DependencyIdentity, DependencyRemovalSource},
    },
    names::FullName,
    sem::{
        ActivationMode, AnalysisError, CreateTrigger, IndexId, SourcePathWithSpan, TableId,
        TriggerIdentity, TriggerRelation,
    },
};

#[derive(Debug)]
pub(crate) struct DependentTrigger(Arc<TriggerIdentity>);

impl DependentTrigger {
    pub(crate) const fn new(identity: Arc<TriggerIdentity>) -> Self {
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
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_dependent_trigger(source.source_span(), &self.0)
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

/// A foreign key identified by its table and catalog name.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct NamedTriggerConstraint {
    table: TableId,
    name: ConstraintName,
}

impl NamedTriggerConstraint {
    /// Table declaring the foreign key.
    pub const fn table(&self) -> TableId {
        self.table
    }
    /// Local catalog name of the constraint.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// An unnamed inline foreign key identified by its catalog slot.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct InlineTriggerConstraint {
    table: TableId,
    slot: usize,
}

impl InlineTriggerConstraint {
    /// Table declaring the foreign key.
    pub const fn table(&self) -> TableId {
        self.table
    }
    /// Stable declaration slot on the table.
    pub const fn slot(&self) -> usize {
        self.slot
    }
}

/// Catalog key for a constraint that generates internal triggers.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum InternalTriggerGenerator {
    /// Table and catalog constraint name.
    Constraint(NamedTriggerConstraint),
    /// Table and stable slot of an unnamed inline foreign key.
    InlineForeignKey(InlineTriggerConstraint),
    /// Backing index of a deferrable key.
    Index(IndexId),
}

impl InternalTriggerGenerator {
    pub(super) fn constraint(table: TableId, name: &str) -> Self {
        Self::Constraint(NamedTriggerConstraint {
            table,
            name: name.into(),
        })
    }

    const fn inline_foreign_key(table: TableId, slot: usize) -> Self {
        Self::InlineForeignKey(InlineTriggerConstraint { table, slot })
    }

    pub(super) const fn index(id: IndexId) -> Self {
        Self::Index(id)
    }

    pub(super) fn foreign_key(identity: &DependencyIdentity) -> Option<Self> {
        match identity {
            DependencyIdentity::Constraint(table, name) => Some(Self::constraint(*table, name)),
            DependencyIdentity::InlineForeignKey(table, slot) => {
                Some(Self::inline_foreign_key(*table, *slot))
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

/// A trigger with a known catalog name.
#[derive(Clone, Debug)]
pub struct NamedTriggerMember {
    identity: TriggerIdentity,
    internal: bool,
}

impl NamedTriggerMember {
    /// Identity used for exact lookup and partition traversal.
    pub const fn identity(&self) -> &TriggerIdentity {
        &self.identity
    }
}

/// A logical member with its effective activation mode.
#[derive(Clone, Debug)]
pub struct GeneratedTriggerMember {
    identity: InternalTriggerIdentity,
    mode: ActivationMode,
}

impl GeneratedTriggerMember {
    /// Constraint-generated identity.
    pub const fn identity(&self) -> &InternalTriggerIdentity {
        &self.identity
    }
    /// Activation in the current catalog layer.
    pub const fn mode(&self) -> ActivationMode {
        self.mode
    }
}

/// One member of a relation's trigger inventory.
#[derive(Clone, Debug)]
pub enum TriggerInventoryMember {
    /// A named trigger and its catalog classification.
    Named(NamedTriggerMember),
    /// A constraint-generated member and its effective mode.
    Generated(GeneratedTriggerMember),
}

impl TriggerInventoryMember {
    /// A user declaration, including a user-defined constraint trigger.
    pub fn user_defined(identity: &TriggerIdentity) -> Self {
        Self::Named(NamedTriggerMember {
            identity: identity.clone(),
            internal: false,
        })
    }

    /// An internal trigger with a known physical name.
    pub fn named_internal(identity: &TriggerIdentity) -> Self {
        Self::Named(NamedTriggerMember {
            identity: identity.clone(),
            internal: true,
        })
    }

    /// A logical trigger derived from a constraint.
    pub const fn generated(identity: InternalTriggerIdentity, mode: ActivationMode) -> Self {
        Self::Generated(GeneratedTriggerMember { identity, mode })
    }

    /// Exact identity when the trigger has a known name.
    pub const fn named_identity(&self) -> Option<&TriggerIdentity> {
        match self {
            Self::Named(member) => Some(&member.identity),
            Self::Generated(_) => None,
        }
    }

    /// Whether PostgreSQL classifies this trigger as internal.
    pub const fn is_internal(&self) -> bool {
        match self {
            Self::Named(member) => member.internal,
            Self::Generated(_) => true,
        }
    }
}

/// Read analyzed triggers through context layers.
pub trait TriggerInfoRead {
    /// Collect trigger members for activation on a resolved relation.
    fn activation_trigger_members(
        &self,
        relation: &FullName,
        scope: TriggerInventoryScope,
    ) -> Result<Vec<TriggerInventoryMember>, AnalysisError> {
        self.relation_activation_triggers(relation, scope)
    }

    #[cfg(test)]
    #[doc(hidden)]
    fn test_triggers(&self, access: FrozenCatalogAccess) -> Option<&TriggerCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_trigger_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<Option<&TriggerBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_trigger_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TriggerBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_trigger_key(&self, access: FrozenCatalogAccess, id: TriggerId) -> Option<&String>;

    /// Direct trigger identities and internal classification for activation.
    /// When internal triggers are requested, return complete membership.
    fn relation_activation_triggers(
        &self,
        _relation: &FullName,
        _scope: TriggerInventoryScope,
    ) -> Result<Vec<TriggerInventoryMember>, AnalysisError>;

    /// Effective activation of a generated member in this layer.
    fn internal_trigger_mode(&self, _identity: &InternalTriggerIdentity) -> ActivationMode;

    /// Resolve a name retained in the static catalog.
    fn named_activation_trigger(&self, identity: &TriggerIdentity) -> Option<TriggerIdentity> {
        self.trigger(identity).map(|_| identity.clone())
    }

    /// Trigger clones affected by recursive activation.
    fn partition_trigger_clones(&self, identity: &TriggerIdentity) -> Vec<TriggerIdentity>;

    /// Look up an exact trigger identity in the effective context layer.
    fn trigger(&self, identity: &TriggerIdentity) -> Option<&Trigger>;
}

/// Registration and removal operations selected by trigger DDL.
pub trait TriggerInfoWrite: Sized {
    /// Register a completed definition in this layer. Ownership is decided by DDL application.
    fn register_trigger(self, trigger: &CreateTrigger) -> Result<Self, AnalysisError>;
    /// Mask a trigger identity in this layer, stopping inherited lookup.
    fn cancel_trigger(
        self,
        identity: &TriggerIdentity,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Self, AnalysisError>;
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
        TriggerRelation::ForeignTable(id) => Some(context.foreign_table_binding(*id)?.name()),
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
