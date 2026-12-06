//! Shared description envelope for schema catalog objects.

use crate::payloads::{CollectionTraversal, ContextHandle};

/// Select a schema object by its exact identity.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeObjectArgs {
    /// Schema handle owned by the current API connection.
    pub context_handle: ContextHandle,
    /// Exact identifier returned by `list_object`.
    pub resource_id: String,
}

/// Retention state of a description category.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum DescribeMetadata<T> {
    /// The complete retained value.
    Present(T),
    /// The category is known to have no value.
    Absent,
    /// The category has no retained data.
    NotRetained,
    /// The retained subset of an incompletely recorded category.
    Partial(T),
}

/// Source file and half-open UTF-8 byte range.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeLocation {
    /// Path recorded by schema initialization.
    pub path: String,
    /// Start offset in bytes.
    pub start: usize,
    /// Exclusive end offset in bytes.
    pub end: usize,
}

/// A retained endpoint of a catalog dependency.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DescribeReference {
    /// An independently identifiable catalog object.
    Object(DescribeObjectReference),
    /// A constraint with a retained name.
    Constraint(DescribeConstraintReference),
    /// An unnamed inline foreign key with a retained declaration position.
    InlineForeignKey(DescribeInlineForeignKeyReference),
}

/// Canonical reference to a standalone catalog object.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeObjectReference {
    /// Canonical resource ID in the selected context.
    pub resource_id: String,
}

/// A named constraint within its owning table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeConstraintReference {
    /// Canonical identity of the owning table.
    pub owner_resource_id: String,
    /// Stored constraint name.
    pub name: String,
}

/// An unnamed inline foreign key within its owning table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeInlineForeignKeyReference {
    /// Canonical identity of the owning table.
    pub owner_resource_id: String,
    /// Declaration slot in the owning table.
    pub slot: usize,
}

/// Kind-specific description fields.
///
/// Concrete kind implementations add variants with typed attributes and children.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DescribeDefinition {}

/// Description of one resolved catalog identity.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeObjectResponse<D = DescribeDefinition> {
    /// Canonical resource ID.
    pub resource_id: String,
    /// Source location of the CREATE statement that established the object.
    pub creation: DescribeMetadata<DescribeLocation>,
    /// Locations of applied ALTER statements in application order.
    pub alterations: DescribeMetadata<Vec<DescribeLocation>>,
    /// Kind-specific typed attributes and child definitions.
    pub definition: D,
    /// Direct dependencies of the object.
    pub dependencies: DescribeMetadata<Vec<DescribeReference>>,
    /// Objects depending directly on the described object.
    pub dependents: DescribeMetadata<Vec<DescribeReference>>,
}

impl<D: Send> CollectionTraversal for DescribeObjectResponse<D> {}
