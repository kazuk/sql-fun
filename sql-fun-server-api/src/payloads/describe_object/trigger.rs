use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeReference};

/// A relation-scoped PostgreSQL or schema-scoped SQLite trigger.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerDefinition {
    /// Trigger identity, target and firing properties.
    attributes: DescribeMetadata<DescribeTriggerAttributes>,
    /// Events, transition aliases and body commands.
    children: DescribeMetadata<DescribeTriggerChildren>,
}
impl
    From<(
        DescribeMetadata<DescribeTriggerAttributes>,
        DescribeMetadata<DescribeTriggerChildren>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeTriggerAttributes>,
            DescribeMetadata<DescribeTriggerChildren>,
        ),
    ) -> Self {
        Self::Trigger(DescribeTriggerDefinition {
            attributes,
            children,
        })
    }
}

/// Firing time.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeTriggerTiming {
    /// Before.
    Before,
    /// After.
    After,
    /// Instead of the original operation.
    InsteadOf,
}
impl DescribeTriggerTiming {
    /// Construct Before.
    #[must_use]
    pub const fn before() -> Self {
        Self::Before
    }
    /// Construct After.
    #[must_use]
    pub const fn after() -> Self {
        Self::After
    }
    /// Construct INSTEAD OF timing.
    #[must_use]
    pub const fn instead_of() -> Self {
        Self::InsteadOf
    }
}

/// Firing frequency.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeTriggerGranularity {
    /// Row.
    Row,
    /// Statement.
    Statement,
}
impl DescribeTriggerGranularity {
    /// Construct Row.
    #[must_use]
    pub const fn row() -> Self {
        Self::Row
    }
    /// Construct Statement.
    #[must_use]
    pub const fn statement() -> Self {
        Self::Statement
    }
}

/// PostgreSQL activation mode.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeTriggerActivation {
    /// Ordinary.
    Ordinary,
    /// Disabled.
    Disabled,
    /// Replica.
    Replica,
    /// Always.
    Always,
}
impl DescribeTriggerActivation {
    /// Construct Ordinary.
    #[must_use]
    pub const fn ordinary() -> Self {
        Self::Ordinary
    }
    /// Construct Disabled.
    #[must_use]
    pub const fn disabled() -> Self {
        Self::Disabled
    }
    /// Construct Replica.
    #[must_use]
    pub const fn replica() -> Self {
        Self::Replica
    }
    /// Construct Always.
    #[must_use]
    pub const fn always() -> Self {
        Self::Always
    }
}

/// Operation that fires a trigger.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeTriggerEventKind {
    /// Insert.
    Insert,
    /// Delete.
    Delete,
    /// Update.
    Update,
    /// Truncate.
    Truncate,
}
impl DescribeTriggerEventKind {
    /// Construct Insert.
    #[must_use]
    pub const fn insert() -> Self {
        Self::Insert
    }
    /// Construct Delete.
    #[must_use]
    pub const fn delete() -> Self {
        Self::Delete
    }
    /// Construct Update.
    #[must_use]
    pub const fn update() -> Self {
        Self::Update
    }
    /// Construct Truncate.
    #[must_use]
    pub const fn truncate() -> Self {
        Self::Truncate
    }
}

/// SQLite body statement kind in source order.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeTriggerCommand {
    /// Insert.
    Insert,
    /// Update.
    Update,
    /// Delete.
    Delete,
    /// Select.
    Select,
    /// Unknown.
    Unknown,
}
impl DescribeTriggerCommand {
    /// Construct Insert.
    #[must_use]
    pub const fn insert() -> Self {
        Self::Insert
    }
    /// Construct Update.
    #[must_use]
    pub const fn update() -> Self {
        Self::Update
    }
    /// Construct Delete.
    #[must_use]
    pub const fn delete() -> Self {
        Self::Delete
    }
    /// Construct Select.
    #[must_use]
    pub const fn select() -> Self {
        Self::Select
    }
    /// Construct Unknown.
    #[must_use]
    pub const fn unknown() -> Self {
        Self::Unknown
    }
}

/// A column named in UPDATE OF.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerColumn {
    /// Name.
    name: String,
    /// Whether the column exists on the target relation.
    resolved: bool,
}
impl DescribeTriggerColumn {
    /// Construct the retained column.
    #[must_use]
    pub fn new(name: &str, resolved: bool) -> Self {
        Self {
            name: name.to_owned(),
            resolved,
        }
    }
}

/// A firing event and its ordered UPDATE OF columns.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerEvent {
    /// Kind.
    kind: DescribeTriggerEventKind,
    /// Columns.
    columns: Vec<DescribeTriggerColumn>,
}
impl DescribeTriggerEvent {
    /// Construct the retained event.
    #[must_use]
    pub const fn new(kind: DescribeTriggerEventKind, columns: Vec<DescribeTriggerColumn>) -> Self {
        Self { kind, columns }
    }
}

/// A transition alias for the old or new row set.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerTransition {
    /// Name.
    name: String,
    /// True for NEW TABLE, false for OLD TABLE.
    is_new: bool,
    /// Relation.
    relation: Option<Vec<String>>,
}
impl DescribeTriggerTransition {
    /// Construct the retained transition.
    #[must_use]
    pub fn new(name: &str, is_new: bool, relation: Option<Vec<String>>) -> Self {
        Self {
            name: name.to_owned(),
            is_new,
            relation,
        }
    }
}

/// PostgreSQL constraint trigger settings.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerConstraint {
    /// Relation.
    relation: Option<Vec<String>>,
    /// Deferrable.
    deferrable: bool,
    /// Initially deferred.
    initially_deferred: bool,
}
impl DescribeTriggerConstraint {
    /// Construct a constraint with the default immediate, non-deferrable settings.
    #[must_use]
    pub const fn new(relation: Option<Vec<String>>) -> Self {
        Self {
            relation,
            deferrable: false,
            initially_deferred: false,
        }
    }

    /// Record whether firing can be deferred.
    #[must_use]
    pub const fn with_deferrable(mut self, value: bool) -> Self {
        self.deferrable = value;
        self
    }

    /// Record whether firing is deferred initially.
    #[must_use]
    pub const fn with_initially_deferred(mut self, value: bool) -> Self {
        self.initially_deferred = value;
        self
    }
}

/// PostgreSQL function name components and trigger arguments.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerFunction {
    /// Name.
    name: Vec<String>,
    /// Arguments.
    arguments: Vec<String>,
}
impl DescribeTriggerFunction {
    /// Construct the retained function.
    #[must_use]
    pub const fn new(name: Vec<String>, arguments: Vec<String>) -> Self {
        Self { name, arguments }
    }
}

/// Firing events, transition aliases and SQLite command kinds.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerChildren {
    /// Events.
    events: Vec<DescribeTriggerEvent>,
    /// Transitions.
    transitions: Vec<DescribeTriggerTransition>,
    /// SQLite command kinds in source order, absent for PostgreSQL.
    commands: Option<Vec<DescribeTriggerCommand>>,
}
impl DescribeTriggerChildren {
    /// Construct the retained children.
    #[must_use]
    pub const fn new(
        events: Vec<DescribeTriggerEvent>,
        transitions: Vec<DescribeTriggerTransition>,
        commands: Option<Vec<DescribeTriggerCommand>>,
    ) -> Self {
        Self {
            events,
            transitions,
            commands,
        }
    }
}

/// Options on the creating statement.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters, Default)]
pub struct DescribeTriggerFlags {
    /// Whether OR REPLACE was specified.
    replaces: bool,
    /// Whether IF NOT EXISTS was specified.
    if_not_exists: bool,
    /// Temporary.
    temporary: bool,
}
impl DescribeTriggerFlags {
    /// Record OR REPLACE.
    #[must_use]
    pub const fn with_replaces(mut self, value: bool) -> Self {
        self.replaces = value;
        self
    }
    /// Record temporary scope.
    #[must_use]
    pub const fn with_temporary(mut self, value: bool) -> Self {
        self.temporary = value;
        self
    }
    /// Record IF NOT EXISTS.
    #[must_use]
    pub const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
    }
}

/// Trigger and target names in catalog order and firing properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeTriggerAttributes {
    /// Direct partition parent in the selected catalog.
    partition_parent: Option<DescribeReference>,
    /// PostgreSQL constraint settings, if specified.
    constraint: Option<DescribeTriggerConstraint>,
    /// PostgreSQL function call, absent for SQLite.
    function: Option<DescribeTriggerFunction>,
    /// Name.
    name: Vec<String>,
    /// Current target relation name components, if available.
    target: Option<Vec<String>>,
    /// Timing.
    timing: DescribeTriggerTiming,
    /// Granularity.
    granularity: DescribeTriggerGranularity,
    /// Effective PostgreSQL mode, absent for SQLite.
    activation: Option<DescribeTriggerActivation>,
    /// Whether a WHEN condition was specified.
    has_predicate: bool,
    /// Options from the CREATE statement.
    flags: DescribeTriggerFlags,
}
impl DescribeTriggerAttributes {
    /// Record the direct partition parent.
    #[must_use]
    pub fn with_partition_parent(mut self, parent: Option<DescribeReference>) -> Self {
        self.partition_parent = parent;
        self
    }

    /// Construct the retained attributes.
    #[must_use]
    pub const fn new(
        name: Vec<String>,
        target: Option<Vec<String>>,
        timing: DescribeTriggerTiming,
        granularity: DescribeTriggerGranularity,
        activation: Option<DescribeTriggerActivation>,
        flags: DescribeTriggerFlags,
        has_predicate: bool,
    ) -> Self {
        Self {
            partition_parent: None,
            constraint: None,
            function: None,
            name,
            target,
            timing,
            granularity,
            activation,
            flags,
            has_predicate,
        }
    }

    /// Include PostgreSQL firing details.
    #[must_use]
    pub fn with_function(
        mut self,
        function: DescribeTriggerFunction,
        constraint: Option<DescribeTriggerConstraint>,
    ) -> Self {
        self.function = Some(function);
        self.constraint = constraint;
        self
    }
}
