use crate::{
    catalog_objects::{EventTrigger, EventTriggerId},
    sem::{AnalysisError, EventTriggerChange, EventTriggerDefinition},
};

/// Look up database-wide event trigger definitions.
pub trait EventTriggerInfoRead {
    /// Return the definition visible in this catalog layer.
    fn event_trigger(&self, _name: &str) -> Option<&EventTrigger> {
        None
    }

    /// Resolve the declaration identity of an event trigger.
    fn event_trigger_id(&self, _name: &str) -> Option<EventTriggerId> {
        None
    }

    /// Read the current name and definition for an event trigger identity.
    fn event_trigger_by_id(&self, _id: EventTriggerId) -> Option<(&str, &EventTrigger)> {
        None
    }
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
