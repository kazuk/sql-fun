use super::{DescribeMetadata, DescribeTypeReference};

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
    )> for super::DescribeDefinition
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
    ) -> Self {
        Self {
            temporary,
            partitioned,
            partition,
            row_security_enabled,
            row_security_forced,
            owner,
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
}

impl DescribeTableChildren {
    /// Construct retained table description data.
    pub fn new(
        columns: Vec<DescribeTableColumn>,
        constraints: Vec<DescribeTableConstraint>,
    ) -> Self {
        Self {
            columns,
            constraints,
        }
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
}

impl DescribeTableColumn {
    /// Construct retained table description data.
    pub fn new(
        name: String,
        sql_type: Option<DescribeTypeReference>,
        not_null: Option<bool>,
    ) -> Self {
        Self {
            name,
            sql_type,
            not_null,
        }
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

/// A retained named table constraint.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableConstraint {
    /// Catalog constraint name.
    name: String,
    /// Constraint kind.
    kind: DescribeTableConstraintKind,
}

impl DescribeTableConstraint {
    /// Construct retained table description data.
    pub fn new(name: String, kind: DescribeTableConstraintKind) -> Self {
        Self { name, kind }
    }

    /// Read the retained name.
    pub fn name(&self) -> &str {
        &self.name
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
    Check,
    /// NOT NULL.
    NotNull,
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
    deferrable: bool,
    period_column: Option<String>,
}

impl DescribeKeyConstraint {
    /// Construct the retained key definition.
    pub fn new(columns: Vec<String>, deferrable: bool, period_column: Option<String>) -> Self {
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
    pub const fn deferrable(&self) -> bool {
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
