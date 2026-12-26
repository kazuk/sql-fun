//! Installed event triggers.
use crate::{
    context::ParseContext,
    sem::{
        EventTriggerDefinition, EventTriggerEvent, EventTriggerMode, OwnerSpecification,
        OwnershipIdentity,
    },
};

/// An event trigger installed in the database.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventTrigger {
    definition: EventTriggerDefinition,
}

impl EventTrigger {
    pub(crate) fn from_definition(
        definition: &EventTriggerDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            definition: definition.clone(),
        }
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.definition.change_owner(owner);
    }

    /// Current enablement, including any inherited ALTER.
    #[must_use]
    pub const fn mode(&self) -> EventTriggerMode {
        self.definition.mode()
    }

    /// Explicit owner, if specified.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.definition.owner()
    }

    /// Database-wide identifier.
    #[must_use]
    pub fn name(&self) -> &str {
        self.definition.name()
    }

    /// Event selected by the declaration.
    #[must_use]
    pub const fn event(&self) -> EventTriggerEvent {
        self.definition.event()
    }

    /// Written TAG values in declaration order, when a filter is present.
    #[must_use]
    pub fn tags(&self) -> Option<&[String]> {
        self.definition.tags()
    }

    /// The exact zero-input routine bound during analysis.
    #[must_use]
    pub const fn function(&self) -> &OwnershipIdentity {
        self.definition.function()
    }
}
