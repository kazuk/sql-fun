#[cfg(test)]
use crate::context::EventTriggerCatalog;
use crate::{
    catalog_objects::{EventTrigger, EventTriggerId},
    context::{DeletedCatalogBinding, EventTriggerBinding, FrozenCatalogAccess},
    sem::{AnalysisError, EventTriggerChange, EventTriggerDefinition},
};

/// Look up database-wide event trigger definitions.
pub trait EventTriggerInfoRead {
    #[cfg(test)]
    #[doc(hidden)]
    fn test_event_triggers(&self, access: FrozenCatalogAccess) -> Option<&EventTriggerCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_event_trigger_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&EventTriggerBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_event_trigger_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, EventTriggerBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_event_trigger_key(
        &self,
        access: FrozenCatalogAccess,
        id: EventTriggerId,
    ) -> Option<&String>;

    /// Return the definition visible in this catalog layer.
    fn event_trigger(&self, _name: &str) -> Option<&EventTrigger>;

    /// Resolve the declaration identity of an event trigger.
    fn event_trigger_id(&self, name: &str) -> Option<EventTriggerId>;

    /// Read the current name and definition for an event trigger identity.
    fn event_trigger_by_id(&self, id: EventTriggerId) -> Option<(&str, &EventTrigger)>;
}

/// Store event trigger definitions in the analysis catalog.
pub trait EventTriggerInfoWrite {
    /// Apply a validated alteration to the installed trigger.
    fn apply_event_trigger_change(
        &mut self,
        change: &EventTriggerChange,
    ) -> Result<(), AnalysisError>;
    /// Remove a resolved trigger and its dependencies.
    fn remove_event_trigger(&mut self, change: &EventTriggerChange) -> Result<(), AnalysisError>;
    /// Apply a validated declaration to this catalog layer.
    fn register_event_trigger(&mut self, definition: &EventTriggerDefinition);
}
