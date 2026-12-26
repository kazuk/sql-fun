use crate::{
    catalog_objects::EventTrigger,
    sem::{AnalysisError, EventTriggerChange, EventTriggerDefinition},
};

/// Look up database-wide event trigger definitions.
pub trait EventTriggerInfoRead {
    /// Return the definition visible in this catalog layer.
    fn event_trigger(&self, _name: &str) -> Option<&EventTrigger> {
        None
    }
}

/// Store event trigger definitions in the analysis catalog.
pub trait EventTriggerInfoWrite {
    /// Replace a resolved definition, moving its dependencies on rename.
    fn replace_event_trigger(
        &mut self,
        old: &str,
        definition: &EventTriggerDefinition,
    ) -> Result<(), AnalysisError>;
    /// Remove a resolved trigger and its dependencies.
    fn remove_event_trigger(&mut self, change: &EventTriggerChange) -> Result<(), AnalysisError>;
    /// Apply a validated declaration to this catalog layer.
    fn register_event_trigger(&mut self, definition: &EventTriggerDefinition);
}
