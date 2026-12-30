//! Installed event triggers.
use crate::{
    context::{ParseContext, RoutineId},
    sem::{EventTriggerDefinition, EventTriggerEvent, EventTriggerMode, OwnerSpecification},
};

/// Identity of one event trigger declaration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct EventTriggerId(u64);

impl EventTriggerId {
    pub(crate) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("event trigger identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(id) => return Self(id),
                Err(observed) => current = observed,
            }
        }
    }
}

/// An event trigger installed in the database.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventTrigger {
    event: EventTriggerEvent,
    tags: Option<Vec<String>>,
    mode: EventTriggerMode,
    owner: Option<OwnerSpecification>,
    function: RoutineId,
}

impl EventTrigger {
    pub(crate) fn from_definition(
        definition: &EventTriggerDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            event: definition.event(),
            tags: definition.tags().map(<[String]>::to_vec),
            mode: EventTriggerMode::Origin,
            owner: None,
            function: definition.function(),
        }
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    pub(crate) const fn change_mode(&mut self, mode: EventTriggerMode) {
        self.mode = mode;
    }

    /// Current enablement, including any inherited ALTER.
    #[must_use]
    pub const fn mode(&self) -> EventTriggerMode {
        self.mode
    }

    /// Explicit owner, if specified.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    /// Event selected by the declaration.
    #[must_use]
    pub const fn event(&self) -> EventTriggerEvent {
        self.event
    }

    /// Written TAG values in declaration order, when a filter is present.
    #[must_use]
    pub fn tags(&self) -> Option<&[String]> {
        self.tags.as_deref()
    }

    /// The selected zero-input routine's stable catalog identity.
    #[must_use]
    pub const fn function(&self) -> RoutineId {
        self.function
    }
}
