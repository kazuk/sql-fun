use crate::sem::EventTriggerDefinition;

/// Look up database-wide event trigger definitions.
pub trait EventTriggerInfoRead {
    /// Return the definition visible in this catalog layer.
    fn event_trigger(&self, _name: &str) -> Option<&EventTriggerDefinition> {
        None
    }
}

/// Store event trigger definitions in the analysis catalog.
pub trait EventTriggerInfoWrite {
    /// Apply a validated declaration to this catalog layer.
    fn register_event_trigger(&mut self, definition: &EventTriggerDefinition);
}
