use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeObjectReference};

/// Typed definition of a PostgreSQL rewrite rule.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeRuleDefinition {
    /// The retained rule properties.
    attributes: DescribeMetadata<DescribeRuleAttributes>,
    /// A rule has no child definitions.
    children: DescribeMetadata<()>,
}

impl
    From<(
        DescribeMetadata<DescribeRuleAttributes>,
        DescribeMetadata<()>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeRuleAttributes>,
            DescribeMetadata<()>,
        ),
    ) -> Self {
        Self::Rule(DescribeRuleDefinition {
            attributes,
            children,
        })
    }
}

/// PostgreSQL rewrite rule event.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DescribeRuleEvent {
    /// Select event.
    Select,
    /// Insert event.
    Insert,
    /// Update event.
    Update,
    /// Delete event.
    Delete,
}
impl DescribeRuleEvent {
    /// Construct the select event.
    #[must_use]
    pub const fn select() -> Self {
        Self::Select
    }
    /// Construct the insert event.
    #[must_use]
    pub const fn insert() -> Self {
        Self::Insert
    }
    /// Construct the update event.
    #[must_use]
    pub const fn update() -> Self {
        Self::Update
    }
    /// Construct the delete event.
    #[must_use]
    pub const fn delete() -> Self {
        Self::Delete
    }
}
/// PostgreSQL rewrite rule activation.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DescribeRuleActivation {
    /// Ordinary activation.
    Ordinary,
    /// Disabled activation.
    Disabled,
    /// Replica activation.
    Replica,
    /// Always activation.
    Always,
}
impl DescribeRuleActivation {
    /// Construct the ordinary activation.
    #[must_use]
    pub const fn ordinary() -> Self {
        Self::Ordinary
    }
    /// Construct the disabled activation.
    #[must_use]
    pub const fn disabled() -> Self {
        Self::Disabled
    }
    /// Construct the replica activation.
    #[must_use]
    pub const fn replica() -> Self {
        Self::Replica
    }
    /// Construct the always activation.
    #[must_use]
    pub const fn always() -> Self {
        Self::Always
    }
}
/// PostgreSQL rewrite rule action.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DescribeRuleAction {
    /// Select action.
    Select,
    /// Insert action.
    Insert,
    /// Update action.
    Update,
    /// Delete action.
    Delete,
    /// The retained statement does not identify its kind. Rule attributes are partial.
    Unknown,
}
impl DescribeRuleAction {
    /// Construct the select action.
    #[must_use]
    pub const fn select() -> Self {
        Self::Select
    }
    /// Construct the insert action.
    #[must_use]
    pub const fn insert() -> Self {
        Self::Insert
    }
    /// Construct the update action.
    #[must_use]
    pub const fn update() -> Self {
        Self::Update
    }
    /// Construct the delete action.
    #[must_use]
    pub const fn delete() -> Self {
        Self::Delete
    }
    /// Construct the unknown action.
    #[must_use]
    pub const fn unknown() -> Self {
        Self::Unknown
    }
}

/// Effective rule properties and a summary of its retained definition.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeRuleAttributes {
    /// Current table or view resource.
    parent: DescribeObjectReference,
    /// Logical name local to the parent.
    name: String,
    /// Operation that fires the rule.
    event: DescribeRuleEvent,
    /// Effective replication firing mode.
    activation: DescribeRuleActivation,
    /// Whether the definition specified OR REPLACE.
    replaces: bool,
    /// Whether actions replace the original operation.
    instead: bool,
    /// Whether the rule has a WHERE condition.
    has_predicate: bool,
    /// Statement kinds in declaration order, empty for DO NOTHING.
    actions: Vec<DescribeRuleAction>,
}
impl DescribeRuleAttributes {
    /// Start with an unconditional DO ALSO rule without OR REPLACE.
    #[must_use]
    pub fn new(
        parent: DescribeObjectReference,
        name: &str,
        event: DescribeRuleEvent,
        activation: DescribeRuleActivation,
        actions: Vec<DescribeRuleAction>,
    ) -> Self {
        Self {
            parent,
            name: name.to_owned(),
            event,
            activation,
            replaces: false,
            instead: false,
            has_predicate: false,
            actions,
        }
    }

    /// Record whether the definition used OR REPLACE.
    #[must_use]
    pub const fn with_replaces(mut self, replaces: bool) -> Self {
        self.replaces = replaces;
        self
    }

    /// Record whether the actions replace the original operation.
    #[must_use]
    pub const fn with_instead(mut self, instead: bool) -> Self {
        self.instead = instead;
        self
    }

    /// Record whether a WHERE condition was specified.
    #[must_use]
    pub const fn with_has_predicate(mut self, has_predicate: bool) -> Self {
        self.has_predicate = has_predicate;
        self
    }
}
