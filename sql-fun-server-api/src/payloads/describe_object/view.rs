use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration, DescribeReference,
    DescribeReplicaIdentity, DescribeTypeReference,
};
use ::serde_json::Value;

/// Typed definition of an ordinary view.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeViewDefinition {
    attributes: DescribeMetadata<DescribeViewAttributes>,
    children: DescribeMetadata<DescribeViewQuery>,
}

impl DescribeViewDefinition {
    /// Read retained view attributes.
    #[must_use]
    pub const fn attributes(&self) -> &DescribeMetadata<DescribeViewAttributes> {
        &self.attributes
    }

    /// Read the retained view query and output columns.
    #[must_use]
    pub const fn children(&self) -> &DescribeMetadata<DescribeViewQuery> {
        &self.children
    }
}

impl
    From<(
        DescribeMetadata<DescribeViewAttributes>,
        DescribeMetadata<DescribeViewQuery>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeViewAttributes>,
            DescribeMetadata<DescribeViewQuery>,
        ),
    ) -> Self {
        Self::View(DescribeViewDefinition {
            attributes,
            children,
        })
    }
}

/// Typed definition of a materialized view.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeMaterializedViewDefinition {
    attributes: DescribeMetadata<DescribeMaterializedViewAttributes>,
    children: DescribeMetadata<DescribeViewQuery>,
}

impl DescribeMaterializedViewDefinition {
    /// Read retained view attributes.
    #[must_use]
    pub const fn attributes(&self) -> &DescribeMetadata<DescribeMaterializedViewAttributes> {
        &self.attributes
    }

    /// Read the retained view query and output columns.
    #[must_use]
    pub const fn children(&self) -> &DescribeMetadata<DescribeViewQuery> {
        &self.children
    }
}

impl
    From<(
        DescribeMetadata<DescribeMaterializedViewAttributes>,
        DescribeMetadata<DescribeViewQuery>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeMaterializedViewAttributes>,
            DescribeMetadata<DescribeViewQuery>,
        ),
    ) -> Self {
        Self::MaterializedView(DescribeMaterializedViewDefinition {
            attributes,
            children,
        })
    }
}

/// Retained materialized view properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeMaterializedViewAttributes {
    /// Whether the defining statement specified IF NOT EXISTS.
    if_not_exists: bool,
    /// Resource ID of the explicitly selected table access method.
    access_method: Option<DescribeReference>,
    /// Retained owner name or session keyword.
    owner: Option<String>,
    /// Effective replica identity.
    replica_identity: DescribeReplicaIdentity,
    /// Recorded GRANT and REVOKE declarations in application order.
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
}

impl DescribeMaterializedViewAttributes {
    /// Construct from the retained materialized view definition.
    #[must_use]
    pub const fn new(
        if_not_exists: bool,
        access_method: Option<DescribeReference>,
        owner: Option<String>,
        replica_identity: DescribeReplicaIdentity,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    ) -> Self {
        Self {
            if_not_exists,
            access_method,
            owner,
            replica_identity,
            privilege_declarations,
        }
    }
}

/// Retained ordinary view properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeViewAttributes {
    /// Retained SQL view options.
    options: Vec<DescribeViewOption>,
    /// Declared CHECK OPTION.
    check_option: DescribeViewCheckOption,
    /// Explicitly retained owner, if available.
    owner: Option<String>,
    /// Effective attached rule references.
    #[serde(default)]
    rules: Vec<DescribeReference>,
    /// Effective attached trigger references.
    #[serde(default)]
    triggers: Vec<DescribeReference>,
    /// Recorded GRANT and REVOKE declarations in application order.
    #[serde(default)]
    privilege_declarations: Vec<DescribePrivilegeDeclaration>,
}

impl DescribeViewAttributes {
    /// Construct ordinary view properties.
    #[must_use]
    pub const fn new(
        options: Vec<DescribeViewOption>,
        check_option: DescribeViewCheckOption,
        owner: Option<String>,
        rules: Vec<DescribeReference>,
        triggers: Vec<DescribeReference>,
        privilege_declarations: Vec<DescribePrivilegeDeclaration>,
    ) -> Self {
        Self {
            options,
            check_option,
            owner,
            rules,
            triggers,
            privilege_declarations,
        }
    }
}

/// Declared SQL CHECK OPTION.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeViewCheckOption {
    /// No declared check option.
    None,
    /// LOCAL CHECK OPTION.
    Local,
    /// CASCADED CHECK OPTION.
    Cascaded,
}

/// Retained declaration of a view option.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeViewOption {
    /// Optional option namespace.
    namespace: Option<String>,
    /// SQL option name.
    name: String,
    /// Retained value, if declared.
    value: Option<Value>,
}

impl DescribeViewOption {
    /// Construct a view option.
    #[must_use]
    pub fn new(namespace: Option<&str>, name: &str, value: Option<Value>) -> Self {
        Self {
            namespace: namespace.map(str::to_owned),
            name: name.to_owned(),
            value,
        }
    }
}

/// Output interface and retained query of a view or materialized view.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeViewQuery {
    /// Output columns in SQL order.
    columns: Vec<DescribeViewColumn>,
    /// Retained defining query.
    query: Value,
}

impl DescribeViewQuery {
    /// Construct a view query description.
    #[must_use]
    pub const fn new(columns: Vec<DescribeViewColumn>, query: Value) -> Self {
        Self { columns, query }
    }
}

/// A column of the view's query output.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeViewColumn {
    /// Effective column name, when known.
    name: Option<String>,
    /// Resolved column type, when available.
    sql_type: Option<DescribeTypeReference>,
    /// Retained output expression.
    expression: Option<Value>,
    /// Standalone default declared on the ordinary view column.
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<Value>,
}

impl DescribeViewColumn {
    /// Construct a view output column.
    #[must_use]
    pub fn new(
        name: Option<&str>,
        sql_type: Option<DescribeTypeReference>,
        expression: Option<Value>,
        default: Option<Value>,
    ) -> Self {
        Self {
            name: name.map(str::to_owned),
            sql_type,
            expression,
            default,
        }
    }
}
