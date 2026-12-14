use crate::{
    ast::{
        DropBehavior, Name,
        deparse::{DeparseError, SqlEmit, SqlWriter},
        postgres::required,
    },
    error::AnalysisError,
    syn::{self, ListOpt, Opt},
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
    cascade: bool,
}

impl EventTriggerDrop {
    /// Whether the statement tolerates a missing name.
    #[must_use]
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    /// Whether CASCADE was requested.
    #[must_use]
    pub const fn cascade(&self) -> bool {
        self.cascade
    }
}

impl EventTriggerAction {
    fn drop_trigger(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        Ok(Self::Drop(EventTriggerDrop {
            if_exists: value.get_missing_ok(),
            cascade: DropBehavior::try_from(value.get_behavior().as_inner())?
                == DropBehavior::Cascade,
        }))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Change {
    name: String,
    action: EventTriggerAction,
}

impl Change {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) const fn action(&self) -> &EventTriggerAction {
        &self.action
    }
}

impl TryFrom<&syn::AlterEventTrigStmt> for Change {
    type Error = AnalysisError;
    fn try_from(value: &syn::AlterEventTrigStmt) -> Result<Self, Self::Error> {
        let mode = match value.get_tgenabled().as_str() {
            "O" => EventTriggerMode::Origin,
            "D" => EventTriggerMode::Disabled,
            "R" => EventTriggerMode::Replica,
            "A" => EventTriggerMode::Always,
            _ => return AnalysisError::raise_unexpected_input("event trigger mode"),
        };
        Ok(Self {
            name: value.get_trigname(),
            action: EventTriggerAction::Mode(mode),
        })
    }
}

impl TryFrom<&syn::RenameStmt> for Change {
    type Error = AnalysisError;
    fn try_from(value: &syn::RenameStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            name: required(
                value.get_object().as_string().get_sval(),
                "event trigger name",
            )?,
            action: EventTriggerAction::Rename(value.get_newname()),
        })
    }
}

impl TryFrom<&syn::DropStmt> for Change {
    type Error = AnalysisError;
    fn try_from(value: &syn::DropStmt) -> Result<Self, Self::Error> {
        let objects = required(value.get_objects().as_inner(), "event trigger targets")?;
        let object = required(objects.first(), "event trigger target")?;
        Ok(Self {
            name: required(object.as_string().get_sval(), "event trigger name")?,
            action: EventTriggerAction::drop_trigger(value)?,
        })
    }
}

impl SqlEmit for Change {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        self.action.emit_target(&self.name, writer)
    }
}

impl EventTriggerAction {
    fn emit_target(&self, name: &str, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(match self {
            Self::Drop(options) if options.if_exists() => "DROP EVENT TRIGGER IF EXISTS ",
            Self::Drop(_) => "DROP EVENT TRIGGER ",
            _ => "ALTER EVENT TRIGGER ",
        });
        writer.ident(name)?;
        match self {
            Self::Rename(new) => {
                writer.sql(" RENAME TO ");
                writer.ident(new)?;
            }
            Self::Mode(mode) => writer.sql(mode.clause()),
            Self::Drop(options) => writer.sql(if options.cascade() {
                " CASCADE"
            } else {
                " RESTRICT"
            }),
        }
        Ok(())
    }
}

impl EventTriggerMode {
    const fn clause(self) -> &'static str {
        match self {
            Self::Origin => " ENABLE",
            Self::Replica => " ENABLE REPLICA",
            Self::Always => " ENABLE ALWAYS",
            Self::Disabled => " DISABLE",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EventTrigger {
    name: String,
    event: String,
    filters: Vec<EventTriggerFilter>,
    function: Name,
}

impl EventTrigger {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn event(&self) -> &str {
        &self.event
    }

    pub(crate) fn filters(&self) -> &[EventTriggerFilter] {
        &self.filters
    }

    pub(crate) const fn function(&self) -> &Name {
        &self.function
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EventTriggerFilter {
    variable: String,
    values: Vec<String>,
}

impl EventTriggerFilter {
    pub(crate) fn variable(&self) -> &str {
        &self.variable
    }

    pub(crate) fn values(&self) -> &[String] {
        &self.values
    }
}

impl TryFrom<&syn::Node> for EventTriggerFilter {
    type Error = AnalysisError;

    fn try_from(node: &syn::Node) -> Result<Self, Self::Error> {
        let filter = required(node.as_def_elem().as_inner(), "event trigger filter")?;
        let list = required(filter.get_arg().as_list().as_inner(), "event trigger tags")?;
        let values = list
            .get_items()
            .as_inner()
            .unwrap_or_default()
            .into_iter()
            .map(|tag| required(tag.as_string().get_sval(), "event trigger tag"))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            variable: filter.get_defname(),
            values,
        })
    }
}

impl TryFrom<&syn::CreateEventTrigStmt> for EventTrigger {
    type Error = AnalysisError;

    fn try_from(value: &syn::CreateEventTrigStmt) -> Result<Self, Self::Error> {
        let filters = value
            .get_whenclause()
            .as_inner()
            .unwrap_or_default()
            .iter()
            .map(EventTriggerFilter::try_from)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            name: value.get_trigname(),
            event: value.get_eventname(),
            filters,
            function: Name::try_from(value.get_funcname())?,
        })
    }
}

impl SqlEmit for EventTrigger {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql("CREATE EVENT TRIGGER ");
        writer.ident(&self.name)?;
        writer.sql(" ON ");
        writer.ident(&self.event)?;
        for (index, filter) in self.filters.iter().enumerate() {
            writer.sql(if index == 0 { " WHEN " } else { " AND " });
            writer.ident(filter.variable())?;
            writer.sql(" IN (");
            for (index, tag) in filter.values().iter().enumerate() {
                if index != 0 {
                    writer.sql(", ");
                }
                writer.string(tag)?;
            }
            writer.sql(")");
        }
        writer.sql(" EXECUTE FUNCTION ");
        writer.names(self.function.parts(), ".")?;
        writer.sql("()");
        Ok(())
    }
}
