use crate::{
    ast::DropBehavior,
    error::AnalysisError,
    syn::{self, Opt},
};

/// PostgreSQL event trigger enablement stored independently of event execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventTriggerMode {
    /// DISABLE.
    Disabled,
    /// ENABLE, the initial mode.
    Origin,
    /// ENABLE REPLICA.
    Replica,
    /// ENABLE ALWAYS.
    Always,
}

/// Requested modification of a database-wide event trigger.
#[derive(Clone, Debug)]
pub enum EventTriggerAction {
    /// Set the firing mode.
    Mode(EventTriggerMode),
    /// Change the database-wide name.
    Rename(String),
    /// Remove this trigger.
    Drop(EventTriggerDrop),
}

/// Options of a DROP EVENT TRIGGER request.
#[derive(Clone, Debug)]
pub struct EventTriggerDrop {
    if_exists: bool,
    behavior: DropBehavior,
}

impl EventTriggerDrop {
    /// Whether the statement tolerates a missing name.
    #[must_use]
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    pub(crate) const fn behavior(&self) -> &DropBehavior {
        &self.behavior
    }
}

impl EventTriggerAction {
    pub(crate) fn drop_trigger(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        Ok(Self::Drop(EventTriggerDrop {
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        }))
    }
}
