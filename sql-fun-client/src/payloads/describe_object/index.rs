use std::collections::BTreeMap;

use crate::payloads::{DescribeDefinition, DescribeMetadata, DescribeReference};

/// Retained definition of an index.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeIndexDefinition {
    attributes: DescribeMetadata<DescribeIndexAttributes>,
    children: DescribeMetadata<DescribeIndexChildren>,
}

impl
    From<(
        DescribeMetadata<DescribeIndexAttributes>,
        DescribeMetadata<DescribeIndexChildren>,
    )> for DescribeDefinition
{
    fn from(
        (attributes, children): (
            DescribeMetadata<DescribeIndexAttributes>,
            DescribeMetadata<DescribeIndexChildren>,
        ),
    ) -> Self {
        Self::Index(DescribeIndexDefinition {
            attributes,
            children,
        })
    }
}

/// Index properties retained in the effective catalog.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeIndexAttributes {
    /// Direct partition parent in the selected catalog.
    partition_parent: Option<DescribeReference>,
    /// Indexed table or materialized view.
    relation: DescribeMetadata<DescribeReference>,
    /// Whether the index enforces uniqueness.
    unique: bool,
    /// Whether the index is deferrable.
    deferrable: bool,
    /// Owning constraint for a constraint-backed index.
    owning_constraint: Option<DescribeReference>,
    /// Retained WHERE expression of a partial index.
    predicate: Option<::serde_json::Value>,
    /// Retained access method and settings.
    settings: DescribeIndexSettings,
}

impl DescribeIndexAttributes {
    /// Record the direct partition parent.
    #[must_use]
    pub fn with_partition_parent(mut self, parent: Option<DescribeReference>) -> Self {
        self.partition_parent = parent;
        self
    }

    /// Construct attributes from the catalog definition.
    #[must_use]
    pub const fn new(
        relation: DescribeMetadata<DescribeReference>,
        unique: bool,
        deferrable: bool,
        owning_constraint: Option<DescribeReference>,
        predicate: Option<::serde_json::Value>,
        settings: DescribeIndexSettings,
    ) -> Self {
        Self {
            partition_parent: None,
            relation,
            unique,
            deferrable,
            owning_constraint,
            predicate,
            settings,
        }
    }
}

/// Retained access method and effective settings.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeIndexSettings {
    access_method: String,
    storage_parameters: BTreeMap<String, DescribeIndexStorageValue>,
    /// Statistics targets in index column order.
    statistics_targets: Vec<DescribeIndexStatisticsTarget>,
}

impl DescribeIndexSettings {
    /// Construct effective settings.
    #[must_use]
    pub fn new(
        access_method: &str,
        storage_parameters: BTreeMap<String, DescribeIndexStorageValue>,
        statistics_targets: Vec<DescribeIndexStatisticsTarget>,
    ) -> Self {
        Self {
            access_method: access_method.to_owned(),
            storage_parameters,
            statistics_targets,
        }
    }
}

/// Effective statistics setting for an index column.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeIndexStatisticsTarget {
    /// One-based index column number.
    column: i32,
    /// Explicit statistics target.
    target: i32,
}

impl DescribeIndexStatisticsTarget {
    /// Construct the setting for one index column.
    #[must_use]
    pub const fn new(column: i32, target: i32) -> Self {
        Self { column, target }
    }
}

/// Typed index storage parameter.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeIndexStorageValue {
    /// `GiST` build buffering policy.
    Buffering(String),
    /// Integral setting.
    Integer(i32),
    /// Boolean setting.
    Boolean(bool),
    /// Floating-point setting.
    Real(f64),
}

/// Ordered key and INCLUDE definitions.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeIndexChildren {
    keys: Vec<DescribeIndexEntry>,
    includes: Vec<DescribeIndexEntry>,
}

impl DescribeIndexChildren {
    /// Construct the two ordered lists of index entries.
    #[must_use]
    pub const fn new(keys: Vec<DescribeIndexEntry>, includes: Vec<DescribeIndexEntry>) -> Self {
        Self { keys, includes }
    }
}

/// One entry in the retained index definition.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize, ::derive_getters::Getters)]
pub struct DescribeIndexEntry {
    element: DescribeIndexElement,
    declared_name: Option<String>,
    order: DescribeIndexOrder,
}

impl DescribeIndexEntry {
    /// Construct an entry from its retained definition.
    #[must_use]
    pub fn new(
        element: DescribeIndexElement,
        declared_name: Option<&str>,
        order: DescribeIndexOrder,
    ) -> Self {
        Self {
            element,
            declared_name: declared_name.map(str::to_owned),
            order,
        }
    }
}

/// Column or expression in an index entry.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeIndexElement {
    /// A column name supplied by a semantic constructor, such as a table constraint.
    ColumnName(String),
    /// A column reference resolved against the indexed relation.
    BoundColumn(::serde_json::Value),
    /// A retained scalar expression.
    Expression(::serde_json::Value),
}

/// Effective order retained for an index entry.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub enum DescribeIndexOrder {
    /// Ascending order.
    Asc,
    /// Descending order.
    Desc,
}

impl DescribeIndexStorageValue {
    /// An integral setting.
    #[must_use]
    pub const fn integer(value: i32) -> Self {
        Self::Integer(value)
    }

    /// A Boolean setting.
    #[must_use]
    pub const fn boolean(value: bool) -> Self {
        Self::Boolean(value)
    }

    /// A floating-point setting.
    #[must_use]
    pub const fn real(value: f64) -> Self {
        Self::Real(value)
    }
}

impl DescribeIndexElement {
    /// A column name retained from a constraint.
    #[must_use]
    pub const fn column_name(value: String) -> Self {
        Self::ColumnName(value)
    }

    /// A bound column definition.
    #[must_use]
    pub const fn bound_column(value: ::serde_json::Value) -> Self {
        Self::BoundColumn(value)
    }

    /// A structured expression definition.
    #[must_use]
    pub const fn expression(value: ::serde_json::Value) -> Self {
        Self::Expression(value)
    }
}

impl DescribeIndexOrder {
    /// Ascending order.
    #[must_use]
    pub const fn asc() -> Self {
        Self::Asc
    }

    /// Descending order.
    #[must_use]
    pub const fn desc() -> Self {
        Self::Desc
    }
}
