use crate::payloads::{
    DescribeDefinition, DescribeMetadata, DescribePrivilegeDeclaration, DescribeTypeReference,
};

/// Typed definition of a table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableDefinition {
    attributes: DescribeMetadata<DescribeTableAttributes>,
    children: DescribeMetadata<DescribeTableChildren>,
}

impl DescribeTableDefinition {
    /// Read retained table attributes.
    pub const fn attributes(&self) -> &DescribeMetadata<DescribeTableAttributes> {
        &self.attributes
    }

    /// Read retained table children.
    pub const fn children(&self) -> &DescribeMetadata<DescribeTableChildren> {
        &self.children
    }
}

impl
    From<(
        DescribeMetadata<DescribeTableAttributes>,
        DescribeMetadata<DescribeTableChildren>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeTableAttributes>,
            DescribeMetadata<DescribeTableChildren>,
        ),
    ) -> Self {
        Self::Table(DescribeTableDefinition {
            attributes,
            children,
        })
    }
}

/// Retained properties of a table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableAttributes {
    /// Whether the table is temporary.
    temporary: bool,
    partitioned: bool,
    partition: bool,
    row_security_enabled: bool,
    row_security_forced: bool,
    owner: Option<String>,
    storage: DescribeTableStorage,
}

impl DescribeTableAttributes {
    /// Construct retained table description data.
    pub fn new(
        temporary: bool,
        partitioned: bool,
        partition: bool,
        row_security_enabled: bool,
        row_security_forced: bool,
        owner: Option<String>,
        storage: DescribeTableStorage,
    ) -> Self {
        Self {
            temporary,
            partitioned,
            partition,
            row_security_enabled,
            row_security_forced,
            owner,
            storage,
        }
    }

    /// Whether this table is partitioned.
    pub const fn partitioned(&self) -> bool {
        self.partitioned
    }

    /// Whether this table is a partition.
    pub const fn partition(&self) -> bool {
        self.partition
    }

    /// Whether row security is enabled.
    pub const fn row_security_enabled(&self) -> bool {
        self.row_security_enabled
    }

    /// Whether row security applies to the owner.
    pub const fn row_security_forced(&self) -> bool {
        self.row_security_forced
    }

    /// Retained storage and replication settings.
    pub const fn storage(&self) -> &DescribeTableStorage {
        &self.storage
    }

    /// Retained owner name or session keyword.
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    /// Read the retained temporary.
    pub fn temporary(&self) -> bool {
        self.temporary
    }
}

/// Retained children of a table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableChildren {
    /// Columns in catalog order.
    columns: Vec<DescribeTableColumn>,
    /// Named table constraints.
    constraints: Vec<DescribeTableConstraint>,
    privileges: Vec<DescribePrivilegeDeclaration>,
    row_type_privileges: Vec<DescribePrivilegeDeclaration>,
    links: DescribeTableLinks,
}

impl DescribeTableChildren {
    /// Construct retained table description data.
    pub fn new(
        columns: Vec<DescribeTableColumn>,
        constraints: Vec<DescribeTableConstraint>,
        privileges: Vec<DescribePrivilegeDeclaration>,
        row_type_privileges: Vec<DescribePrivilegeDeclaration>,
        links: DescribeTableLinks,
    ) -> Self {
        Self {
            columns,
            constraints,
            privileges,
            row_type_privileges,
            links,
        }
    }

    /// IDs of related schema objects retained by the table and catalog.
    pub const fn links(&self) -> &DescribeTableLinks {
        &self.links
    }

    /// Recorded privileges on the table.
    pub fn privileges(&self) -> &[DescribePrivilegeDeclaration] {
        &self.privileges
    }

    /// Recorded privileges on the table's row type.
    pub fn row_type_privileges(&self) -> &[DescribePrivilegeDeclaration] {
        &self.row_type_privileges
    }

    /// Read the retained columns.
    pub fn columns(&self) -> &[DescribeTableColumn] {
        &self.columns
    }

    /// Read the retained constraints.
    pub fn constraints(&self) -> &[DescribeTableConstraint] {
        &self.constraints
    }
}

/// A retained table column.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableColumn {
    /// Catalog column name.
    name: String,
    /// Retained type spelling.
    sql_type: Option<DescribeTypeReference>,
    /// Retained NOT NULL state.
    not_null: Option<bool>,
    declaration: DescribeColumnDeclaration,
    constraints: Vec<DescribeTableConstraint>,
}

impl DescribeTableColumn {
    /// Construct retained table description data.
    pub fn new(
        name: String,
        sql_type: Option<DescribeTypeReference>,
        not_null: Option<bool>,
        declaration: DescribeColumnDeclaration,
        constraints: Vec<DescribeTableConstraint>,
    ) -> Self {
        Self {
            name,
            sql_type,
            not_null,
            declaration,
            constraints,
        }
    }

    /// Retained column constraints in declaration order.
    pub fn constraints(&self) -> &[DescribeTableConstraint] {
        &self.constraints
    }

    /// Retained declaration details.
    pub const fn declaration(&self) -> &DescribeColumnDeclaration {
        &self.declaration
    }

    /// Read the retained name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Read the retained sql type.
    pub const fn sql_type(&self) -> Option<&DescribeTypeReference> {
        self.sql_type.as_ref()
    }

    /// Read the retained not null.
    pub fn not_null(&self) -> Option<bool> {
        self.not_null
    }
}

/// A retained table or inline column constraint.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableConstraint {
    /// Catalog constraint name.
    name: Option<String>,
    /// Constraint kind.
    kind: DescribeTableConstraintKind,
}

impl DescribeTableConstraint {
    /// Construct retained table description data.
    pub fn new(name: Option<String>, kind: DescribeTableConstraintKind) -> Self {
        Self { name, kind }
    }

    /// Read the retained name.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Read the retained kind.
    pub fn kind(&self) -> &DescribeTableConstraintKind {
        &self.kind
    }
}

/// Supported table constraint kinds.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", content = "definition", rename_all = "snake_case")]
pub enum DescribeTableConstraintKind {
    /// CHECK.
    Check(DescribeCheckConstraint),
    /// NOT NULL.
    NotNull(DescribeNullabilityConstraint),
    /// An explicit NULL constraint.
    Null(DescribeNullabilityConstraint),
    /// PRIMARY KEY.
    PrimaryKey(DescribeKeyConstraint),
    /// UNIQUE.
    Unique(DescribeKeyConstraint),
    /// FOREIGN KEY.
    ForeignKey(DescribeForeignKeyConstraint),
}

/// Retained definition shared by primary and unique keys.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeKeyConstraint {
    columns: Vec<String>,
    deferrable: Option<bool>,
    period_column: Option<String>,
}

impl DescribeKeyConstraint {
    /// Construct the retained key definition.
    pub fn new(
        columns: Vec<String>,
        deferrable: Option<bool>,
        period_column: Option<String>,
    ) -> Self {
        Self {
            columns,
            deferrable,
            period_column,
        }
    }

    /// Key columns in declaration order.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Whether the key may be deferred.
    pub const fn deferrable(&self) -> Option<bool> {
        self.deferrable
    }

    /// Retained temporal key column.
    pub fn period_column(&self) -> Option<&str> {
        self.period_column.as_deref()
    }
}

/// Retained definition of a foreign key.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeForeignKeyConstraint {
    source_columns: Vec<String>,
    target_table: Option<String>,
    target_columns: Option<Vec<String>>,
    supporting_index: Option<String>,
    actions: DescribeForeignKeyActions,
}

impl DescribeForeignKeyConstraint {
    /// Construct the retained foreign key definition.
    pub fn new(
        source_columns: Vec<String>,
        target_table: Option<String>,
        target_columns: Option<Vec<String>>,
        supporting_index: Option<String>,
        actions: DescribeForeignKeyActions,
    ) -> Self {
        Self {
            source_columns,
            target_table,
            target_columns,
            supporting_index,
            actions,
        }
    }

    /// Retained referential actions.
    pub const fn actions(&self) -> &DescribeForeignKeyActions {
        &self.actions
    }

    /// Referring columns in declaration order.
    pub fn source_columns(&self) -> &[String] {
        &self.source_columns
    }

    /// Referenced table resource ID, when retained and resolvable.
    pub fn target_table(&self) -> Option<&str> {
        self.target_table.as_deref()
    }

    /// Retained referenced columns in declaration order.
    pub fn target_columns(&self) -> Option<&[String]> {
        self.target_columns.as_deref()
    }

    /// Referenced supporting index resource ID, when retained.
    pub fn supporting_index(&self) -> Option<&str> {
        self.supporting_index.as_deref()
    }
}

/// Retained foreign key actions and affected delete columns.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeForeignKeyActions {
    delete: Option<DescribeForeignKeyAction>,
    update: Option<DescribeForeignKeyAction>,
    delete_columns: Vec<String>,
}

impl DescribeForeignKeyActions {
    /// Construct the recorded actions and delete column subset.
    pub fn new(
        delete: Option<DescribeForeignKeyAction>,
        update: Option<DescribeForeignKeyAction>,
        delete_columns: Vec<String>,
    ) -> Self {
        Self {
            delete,
            update,
            delete_columns,
        }
    }

    /// Recorded ON DELETE action.
    pub const fn delete(&self) -> Option<&DescribeForeignKeyAction> {
        self.delete.as_ref()
    }

    /// Recorded ON UPDATE action.
    pub const fn update(&self) -> Option<&DescribeForeignKeyAction> {
        self.update.as_ref()
    }

    /// Columns affected by the delete action.
    pub fn delete_columns(&self) -> &[String] {
        &self.delete_columns
    }
}

/// A declared action on the referenced row.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeForeignKeyAction {
    /// NO ACTION.
    NoAction,
    /// RESTRICT.
    Restrict,
    /// SET NULL.
    SetNull,
    /// SET DEFAULT.
    SetDefault,
    /// CASCADE.
    Cascade,
}

/// Retained check expression and constraint enforcement properties.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeCheckConstraint {
    expression: ::serde_json::Value,
    no_inherit: bool,
    enforced: Option<bool>,
    validated: Option<bool>,
}

impl DescribeCheckConstraint {
    /// Construct a check constraint from its retained definition.
    pub fn new(
        expression: ::serde_json::Value,
        no_inherit: bool,
        enforced: Option<bool>,
        validated: Option<bool>,
    ) -> Self {
        Self {
            expression,
            no_inherit,
            enforced,
            validated,
        }
    }

    /// Structured analyzed expression.
    pub const fn expression(&self) -> &::serde_json::Value {
        &self.expression
    }

    /// Whether the constraint is declared NO INHERIT.
    pub const fn no_inherit(&self) -> bool {
        self.no_inherit
    }

    /// Explicit enforcement choice when available.
    pub const fn enforced(&self) -> Option<bool> {
        self.enforced
    }

    /// Whether the check is validated.
    pub const fn validated(&self) -> Option<bool> {
        self.validated
    }
}

/// Retained details of a column declaration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeColumnDeclaration {
    default_expression: Option<::serde_json::Value>,
    identity_always: Option<bool>,
    generated: Option<DescribeGeneratedColumn>,
    collation: Option<String>,
}

impl DescribeColumnDeclaration {
    /// Construct the column declaration details retained in the catalog.
    pub fn new(
        default_expression: Option<::serde_json::Value>,
        identity_always: Option<bool>,
        generated: Option<DescribeGeneratedColumn>,
        collation: Option<String>,
    ) -> Self {
        Self {
            default_expression,
            identity_always,
            generated,
            collation,
        }
    }

    /// Structured analyzed default expression.
    pub const fn default_expression(&self) -> Option<&::serde_json::Value> {
        self.default_expression.as_ref()
    }

    /// Whether an identity column uses GENERATED ALWAYS.
    pub const fn identity_always(&self) -> Option<bool> {
        self.identity_always
    }

    /// Retained generated column definition.
    pub const fn generated(&self) -> Option<&DescribeGeneratedColumn> {
        self.generated.as_ref()
    }

    /// The retained collation name.
    pub fn collation(&self) -> Option<&str> {
        self.collation.as_deref()
    }
}

/// Structured generated column definition.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeGeneratedColumn {
    expression: ::serde_json::Value,
    stored: Option<bool>,
}

impl DescribeGeneratedColumn {
    /// Construct the retained generation expression and storage mode.
    pub const fn new(expression: ::serde_json::Value, stored: Option<bool>) -> Self {
        Self { expression, stored }
    }

    /// Structured analyzed generation expression.
    pub const fn expression(&self) -> &::serde_json::Value {
        &self.expression
    }

    /// Whether the generated value is stored or computed at read time, if specified.
    pub const fn stored(&self) -> Option<bool> {
        self.stored
    }
}

/// Retained properties of an explicit column nullability constraint.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeNullabilityConstraint {
    column: String,
    no_inherit: bool,
    validated: bool,
}

impl DescribeNullabilityConstraint {
    /// Construct the retained nullability constraint definition.
    pub fn new(column: String, no_inherit: bool, validated: bool) -> Self {
        Self {
            column,
            no_inherit,
            validated,
        }
    }

    /// Name of the constrained column.
    pub fn column(&self) -> &str {
        &self.column
    }

    /// Whether the constraint is declared NO INHERIT.
    pub const fn no_inherit(&self) -> bool {
        self.no_inherit
    }

    /// Whether the constraint is validated.
    pub const fn validated(&self) -> bool {
        self.validated
    }
}

/// Retained storage and replication settings of a table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableStorage {
    clustered_on: Option<String>,
    replica_identity: DescribeReplicaIdentity,
}

impl DescribeTableStorage {
    /// Construct settings from the semantic table definition.
    pub fn new(clustered_on: Option<String>, replica_identity: DescribeReplicaIdentity) -> Self {
        Self {
            clustered_on,
            replica_identity,
        }
    }

    /// Retained clustering index name.
    pub fn clustered_on(&self) -> Option<&str> {
        self.clustered_on.as_deref()
    }

    /// Configured replica identity.
    pub const fn replica_identity(&self) -> &DescribeReplicaIdentity {
        &self.replica_identity
    }
}

/// Retained replica identity mode.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "mode", content = "resource_id", rename_all = "snake_case")]
pub enum DescribeReplicaIdentity {
    /// The primary key, if present.
    Default,
    /// The full row.
    Full,
    /// No identifying information.
    Nothing,
    /// Selected index resource ID, if still present.
    UsingIndex(Option<String>),
}

/// Retained relations between the table and independently describable objects.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableLinks {
    indexes: Vec<String>,
    serial_sequences: Vec<String>,
    triggers: Vec<String>,
    rules: Vec<String>,
}

impl DescribeTableLinks {
    /// Construct links from the effective catalog.
    pub fn new(
        indexes: Vec<String>,
        serial_sequences: Vec<String>,
        triggers: Vec<String>,
        rules: Vec<String>,
    ) -> Self {
        Self {
            indexes,
            serial_sequences,
            triggers,
            rules,
        }
    }

    /// Index resource IDs.
    pub fn indexes(&self) -> &[String] {
        &self.indexes
    }

    /// Resource IDs of retained serial-column sequences.
    pub fn serial_sequences(&self) -> &[String] {
        &self.serial_sequences
    }

    /// Trigger resource IDs.
    pub fn triggers(&self) -> &[String] {
        &self.triggers
    }

    /// Rule resource IDs.
    pub fn rules(&self) -> &[String] {
        &self.rules
    }
}
