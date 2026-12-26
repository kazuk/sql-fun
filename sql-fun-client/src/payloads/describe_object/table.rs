use crate::payloads::{
    DescribeConstraintReference, DescribeDefinition, DescribeIndexEntry, DescribeMetadata,
    DescribePrivilegeDeclaration, DescribeReference, DescribeTypeReference,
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
    #[must_use]
    pub const fn attributes(&self) -> &DescribeMetadata<DescribeTableAttributes> {
        &self.attributes
    }

    /// Read retained table children.
    #[must_use]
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
    #[serde(flatten)]
    partitioning: DescribeTablePartitioning,
    #[serde(flatten)]
    row_security: DescribeTableRowSecurity,
    owner: Option<String>,
    storage: DescribeTableStorage,
}

impl DescribeTableAttributes {
    /// Construct retained table description data.
    #[must_use]
    pub const fn new(
        temporary: bool,
        partitioning: DescribeTablePartitioning,
        row_security: DescribeTableRowSecurity,
        owner: Option<String>,
        storage: DescribeTableStorage,
    ) -> Self {
        Self {
            temporary,
            partitioning,
            row_security,
            owner,
            storage,
        }
    }

    /// Whether this table is partitioned.
    #[must_use]
    pub const fn partitioned(&self) -> bool {
        self.partitioning.partitioned
    }

    /// Whether this table is a partition.
    #[must_use]
    pub const fn partition(&self) -> bool {
        self.partitioning.partition
    }

    /// Whether row security is enabled.
    #[must_use]
    pub const fn row_security_enabled(&self) -> bool {
        self.row_security.row_security_enabled
    }

    /// Whether row security applies to the owner.
    #[must_use]
    pub const fn row_security_forced(&self) -> bool {
        self.row_security.row_security_forced
    }

    /// Retained storage and replication settings.
    #[must_use]
    pub const fn storage(&self) -> &DescribeTableStorage {
        &self.storage
    }

    /// Retained owner name or session keyword.
    #[must_use]
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    /// Read the retained temporary.
    #[must_use]
    pub const fn temporary(&self) -> bool {
        self.temporary
    }
}

/// Retained partition relationships.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTablePartitioning {
    partitioned: bool,
    partition: bool,
}

impl DescribeTablePartitioning {
    /// Capture whether the table has partitions and whether it is a partition.
    #[must_use]
    pub const fn new(partitioned: bool, partition: bool) -> Self {
        Self {
            partitioned,
            partition,
        }
    }
}

/// Retained row security configuration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableRowSecurity {
    row_security_enabled: bool,
    row_security_forced: bool,
}

impl DescribeTableRowSecurity {
    /// Capture whether row security is enabled and forced.
    #[must_use]
    pub const fn new(row_security_enabled: bool, row_security_forced: bool) -> Self {
        Self {
            row_security_enabled,
            row_security_forced,
        }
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
    #[must_use]
    pub const fn new(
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
    #[must_use]
    pub const fn links(&self) -> &DescribeTableLinks {
        &self.links
    }

    /// Recorded privileges on the table.
    #[must_use]
    pub fn privileges(&self) -> &[DescribePrivilegeDeclaration] {
        &self.privileges
    }

    /// Recorded privileges on the table's row type.
    #[must_use]
    pub fn row_type_privileges(&self) -> &[DescribePrivilegeDeclaration] {
        &self.row_type_privileges
    }

    /// Read the retained columns.
    #[must_use]
    pub fn columns(&self) -> &[DescribeTableColumn] {
        &self.columns
    }

    /// Read the retained constraints.
    #[must_use]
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
    #[must_use]
    pub const fn new(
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
    #[must_use]
    pub fn constraints(&self) -> &[DescribeTableConstraint] {
        &self.constraints
    }

    /// Retained declaration details.
    #[must_use]
    pub const fn declaration(&self) -> &DescribeColumnDeclaration {
        &self.declaration
    }

    /// Read the retained name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Read the retained sql type.
    #[must_use]
    pub const fn sql_type(&self) -> Option<&DescribeTypeReference> {
        self.sql_type.as_ref()
    }

    /// Read the retained not null.
    #[must_use]
    pub const fn not_null(&self) -> Option<bool> {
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
    #[must_use]
    pub const fn new(name: Option<String>, kind: DescribeTableConstraintKind) -> Self {
        Self { name, kind }
    }

    /// Read the retained name.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Read the retained kind.
    #[must_use]
    pub const fn kind(&self) -> &DescribeTableConstraintKind {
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
    /// PostgreSQL exclusion constraint.
    Exclusion(DescribeExclusionConstraint),
    /// UNIQUE.
    Unique(DescribeKeyConstraint),
    /// FOREIGN KEY.
    ForeignKey(DescribeForeignKeyConstraint),
}

/// Exclusion comparisons in index order and the timing of conflict checks.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeExclusionConstraint {
    keys: Vec<DescribeIndexEntry>,
    operators: Vec<Option<DescribeReference>>,
    access_method: String,
    deferrable: bool,
    initially_deferred: bool,
    owned_index: Option<String>,
    tablespace: Option<String>,
}

impl DescribeExclusionConstraint {
    /// Construct a description from the retained exclusion declaration.
    #[must_use]
    pub fn new(
        keys: Vec<DescribeIndexEntry>,
        operators: Vec<Option<DescribeReference>>,
        access_method: &str,
        deferrable: bool,
        initially_deferred: bool,
        owned_index: Option<String>,
        tablespace: Option<&str>,
    ) -> Self {
        Self {
            keys,
            operators,
            access_method: access_method.to_owned(),
            deferrable,
            initially_deferred,
            owned_index,
            tablespace: tablespace.map(str::to_owned),
        }
    }
}

/// Retained definition shared by primary and unique keys.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeKeyConstraint {
    columns: Vec<String>,
    deferrable: Option<bool>,
    initially_deferred: Option<bool>,
    period_column: Option<String>,
    owned_index: Option<String>,
}

impl DescribeKeyConstraint {
    /// Construct the retained key definition.
    #[must_use]
    pub const fn new(
        columns: Vec<String>,
        deferrable: Option<bool>,
        initially_deferred: Option<bool>,
        period_column: Option<String>,
        owned_index: Option<String>,
    ) -> Self {
        Self {
            columns,
            deferrable,
            initially_deferred,
            period_column,
            owned_index,
        }
    }

    /// Resource ID of the owned index, if the catalog retains the association.
    #[must_use]
    pub fn owned_index(&self) -> Option<&str> {
        self.owned_index.as_deref()
    }

    /// Key columns in declaration order.
    #[must_use]
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Whether the key may be deferred.
    #[must_use]
    pub const fn deferrable(&self) -> Option<bool> {
        self.deferrable
    }

    /// Whether a deferrable key is initially deferred, when retained.
    #[must_use]
    pub const fn initially_deferred(&self) -> Option<bool> {
        self.initially_deferred
    }

    /// Retained temporal key column.
    #[must_use]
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
    options: DescribeForeignKeyOptions,
    temporal_key: Option<DescribeConstraintReference>,
}

impl DescribeForeignKeyConstraint {
    /// Construct the retained foreign key definition.
    #[must_use]
    pub const fn new(
        source_columns: Vec<String>,
        target_table: Option<String>,
        target_columns: Option<Vec<String>>,
        supporting_index: Option<String>,
        actions: DescribeForeignKeyActions,
        options: DescribeForeignKeyOptions,
        temporal_key: Option<DescribeConstraintReference>,
    ) -> Self {
        Self {
            source_columns,
            target_table,
            target_columns,
            supporting_index,
            actions,
            options,
            temporal_key,
        }
    }

    /// The target constraint selected for a temporal foreign key.
    #[must_use]
    pub const fn temporal_key(&self) -> Option<&DescribeConstraintReference> {
        self.temporal_key.as_ref()
    }

    /// Retained match, deferral and validation settings.
    #[must_use]
    pub const fn options(&self) -> &DescribeForeignKeyOptions {
        &self.options
    }

    /// Retained referential actions.
    #[must_use]
    pub const fn actions(&self) -> &DescribeForeignKeyActions {
        &self.actions
    }

    /// Referring columns in declaration order.
    #[must_use]
    pub fn source_columns(&self) -> &[String] {
        &self.source_columns
    }

    /// Referenced table resource ID, when retained and resolvable.
    #[must_use]
    pub fn target_table(&self) -> Option<&str> {
        self.target_table.as_deref()
    }

    /// Retained referenced columns in declaration order.
    #[must_use]
    pub fn target_columns(&self) -> Option<&[String]> {
        self.target_columns.as_deref()
    }

    /// Referenced supporting index resource ID, when retained.
    #[must_use]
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
    #[must_use]
    pub const fn new(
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
    #[must_use]
    pub const fn delete(&self) -> Option<&DescribeForeignKeyAction> {
        self.delete.as_ref()
    }

    /// Recorded ON UPDATE action.
    #[must_use]
    pub const fn update(&self) -> Option<&DescribeForeignKeyAction> {
        self.update.as_ref()
    }

    /// Columns affected by the delete action.
    #[must_use]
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
    #[must_use]
    pub const fn new(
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
    #[must_use]
    pub const fn expression(&self) -> &::serde_json::Value {
        &self.expression
    }

    /// Whether the constraint is declared NO INHERIT.
    #[must_use]
    pub const fn no_inherit(&self) -> bool {
        self.no_inherit
    }

    /// Explicit enforcement choice when available.
    #[must_use]
    pub const fn enforced(&self) -> Option<bool> {
        self.enforced
    }

    /// Whether the check is validated.
    #[must_use]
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
    statistics: DescribeColumnStatistics,
}

impl DescribeColumnDeclaration {
    /// Construct the column declaration details retained in the catalog.
    #[must_use]
    pub const fn new(
        default_expression: Option<::serde_json::Value>,
        identity_always: Option<bool>,
        generated: Option<DescribeGeneratedColumn>,
        collation: Option<String>,
        statistics: DescribeColumnStatistics,
    ) -> Self {
        Self {
            default_expression,
            identity_always,
            generated,
            collation,
            statistics,
        }
    }

    /// Structured analyzed default expression.
    #[must_use]
    pub const fn default_expression(&self) -> Option<&::serde_json::Value> {
        self.default_expression.as_ref()
    }

    /// Whether an identity column uses GENERATED ALWAYS.
    #[must_use]
    pub const fn identity_always(&self) -> Option<bool> {
        self.identity_always
    }

    /// Retained generated column definition.
    #[must_use]
    pub const fn generated(&self) -> Option<&DescribeGeneratedColumn> {
        self.generated.as_ref()
    }

    /// Retained planner settings for this column.
    #[must_use]
    pub const fn statistics(&self) -> &DescribeColumnStatistics {
        &self.statistics
    }

    /// The retained collation name.
    #[must_use]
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
    #[must_use]
    pub const fn new(expression: ::serde_json::Value, stored: Option<bool>) -> Self {
        Self { expression, stored }
    }

    /// Structured analyzed generation expression.
    #[must_use]
    pub const fn expression(&self) -> &::serde_json::Value {
        &self.expression
    }

    /// Whether the generated value is stored or computed at read time, if specified.
    #[must_use]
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
    #[must_use]
    pub const fn new(column: String, no_inherit: bool, validated: bool) -> Self {
        Self {
            column,
            no_inherit,
            validated,
        }
    }

    /// Name of the constrained column.
    #[must_use]
    pub fn column(&self) -> &str {
        &self.column
    }

    /// Whether the constraint is declared NO INHERIT.
    #[must_use]
    pub const fn no_inherit(&self) -> bool {
        self.no_inherit
    }

    /// Whether the constraint is validated.
    #[must_use]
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
    #[must_use]
    pub const fn new(
        clustered_on: Option<String>,
        replica_identity: DescribeReplicaIdentity,
    ) -> Self {
        Self {
            clustered_on,
            replica_identity,
        }
    }

    /// Retained clustering index name.
    #[must_use]
    pub fn clustered_on(&self) -> Option<&str> {
        self.clustered_on.as_deref()
    }

    /// Configured replica identity.
    #[must_use]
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
    inheritance_parents: Vec<String>,
    inheritance_children: Vec<String>,
    partition_parent: Option<String>,
    partition_children: Vec<String>,
    of_type: Option<DescribeTypeReference>,
}

impl DescribeTableLinks {
    /// Construct links from the effective catalog.
    #[must_use]
    pub const fn new(
        indexes: Vec<String>,
        serial_sequences: Vec<String>,
        triggers: Vec<String>,
        rules: Vec<String>,
        inheritance_parents: Vec<String>,
        inheritance_children: Vec<String>,
        of_type: Option<DescribeTypeReference>,
    ) -> Self {
        Self {
            indexes,
            serial_sequences,
            triggers,
            rules,
            inheritance_parents,
            inheritance_children,
            partition_parent: None,
            partition_children: Vec::new(),
            of_type,
        }
    }

    /// Include direct partition links in the selected catalog.
    #[must_use]
    pub fn with_partitions(mut self, parent: Option<String>, children: Vec<String>) -> Self {
        self.partition_parent = parent;
        self.partition_children = children;
        self
    }
    /// Direct partition parent resource ID.
    #[must_use]
    pub fn partition_parent(&self) -> Option<&str> {
        self.partition_parent.as_deref()
    }

    /// Direct partition child resource IDs.
    #[must_use]
    pub fn partition_children(&self) -> &[String] {
        &self.partition_children
    }

    /// Direct inheritance parents in declaration order.
    #[must_use]
    pub fn inheritance_parents(&self) -> &[String] {
        &self.inheritance_parents
    }

    /// Direct inheritance children in the selected catalog.
    #[must_use]
    pub fn inheritance_children(&self) -> &[String] {
        &self.inheritance_children
    }

    /// Composite type associated with a typed table.
    #[must_use]
    pub const fn of_type(&self) -> Option<&DescribeTypeReference> {
        self.of_type.as_ref()
    }

    /// Index resource IDs.
    #[must_use]
    pub fn indexes(&self) -> &[String] {
        &self.indexes
    }

    /// Resource IDs of retained serial-column sequences.
    #[must_use]
    pub fn serial_sequences(&self) -> &[String] {
        &self.serial_sequences
    }

    /// Trigger resource IDs.
    #[must_use]
    pub fn triggers(&self) -> &[String] {
        &self.triggers
    }

    /// Rule resource IDs.
    #[must_use]
    pub fn rules(&self) -> &[String] {
        &self.rules
    }
}

/// Retained foreign key match, deferral and validation settings.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeForeignKeyOptions {
    match_type: Option<DescribeForeignKeyMatch>,
    deferrable: Option<bool>,
    initially_deferred: Option<bool>,
    validated: Option<bool>,
}

impl DescribeForeignKeyOptions {
    /// Construct recorded options without assuming values for unavailable metadata.
    #[must_use]
    pub const fn new(
        match_type: Option<DescribeForeignKeyMatch>,
        deferrable: Option<bool>,
        initially_deferred: Option<bool>,
        validated: Option<bool>,
    ) -> Self {
        Self {
            match_type,
            deferrable,
            initially_deferred,
            validated,
        }
    }

    /// Explicit match type.
    #[must_use]
    pub const fn match_type(&self) -> Option<&DescribeForeignKeyMatch> {
        self.match_type.as_ref()
    }

    /// Whether the check may be deferred.
    #[must_use]
    pub const fn deferrable(&self) -> Option<bool> {
        self.deferrable
    }

    /// Whether the check is initially deferred.
    #[must_use]
    pub const fn initially_deferred(&self) -> Option<bool> {
        self.initially_deferred
    }

    /// Whether existing rows were validated.
    #[must_use]
    pub const fn validated(&self) -> Option<bool> {
        self.validated
    }
}

/// Explicit foreign key match type.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescribeForeignKeyMatch {
    /// MATCH SIMPLE.
    Simple,
    /// MATCH FULL.
    Full,
    /// MATCH PARTIAL.
    Partial,
}

/// Retained per-column statistics settings.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeColumnStatistics {
    target: Option<i32>,
    distinct: Option<f64>,
    inherited_distinct: Option<f64>,
}

impl DescribeColumnStatistics {
    /// Construct settings without assuming the database defaults.
    #[must_use]
    pub const fn new(
        target: Option<i32>,
        distinct: Option<f64>,
        inherited_distinct: Option<f64>,
    ) -> Self {
        Self {
            target,
            distinct,
            inherited_distinct,
        }
    }

    /// Explicit statistics target.
    #[must_use]
    pub const fn target(&self) -> Option<i32> {
        self.target
    }

    /// Explicit estimate of distinct values.
    #[must_use]
    pub const fn distinct(&self) -> Option<f64> {
        self.distinct
    }

    /// Explicit estimate of distinct values including inheritance.
    #[must_use]
    pub const fn inherited_distinct(&self) -> Option<f64> {
        self.inherited_distinct
    }
}
