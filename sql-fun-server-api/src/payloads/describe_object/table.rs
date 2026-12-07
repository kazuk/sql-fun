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
}

impl DescribeTableAttributes {
    /// Construct retained table description data.
    pub fn new(temporary: bool) -> Self {
        Self { temporary }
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
#[serde(rename_all = "snake_case")]
pub enum DescribeTableConstraintKind {
    /// CHECK.
    Check,
    /// NOT NULL.
    NotNull,
    /// PRIMARY KEY.
    PrimaryKey,
    /// UNIQUE.
    Unique,
    /// FOREIGN KEY.
    ForeignKey,
}
