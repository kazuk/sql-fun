//! Shared description envelope for schema catalog objects.

use crate::payloads::{CollectionTraversal, ContextHandle};

/// Select a schema object by its exact identity.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeObjectArgs {
    /// Schema handle owned by the current API connection.
    context_handle: ContextHandle,
    /// Exact identifier returned by `list_object`.
    resource_id: String,
}

impl DescribeObjectArgs {
    /// Construct a description request.
    #[must_use]
    pub fn new(context_handle: &ContextHandle, resource_id: &str) -> Self {
        Self {
            context_handle: context_handle.clone(),
            resource_id: resource_id.to_owned(),
        }
    }

    /// Read the context handle.
    #[must_use]
    pub const fn context_handle(&self) -> &ContextHandle {
        &self.context_handle
    }

    /// Return the canonical resource ID.
    #[must_use]
    pub fn resource_id(&self) -> &str {
        &self.resource_id
    }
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
    path: String,
    /// Start offset in bytes.
    start: usize,
    /// Exclusive end offset in bytes.
    end: usize,
}

impl DescribeLocation {
    /// Construct a source location.
    #[must_use]
    pub fn new(path: &str, start: usize, end: usize) -> Self {
        Self {
            path: path.to_owned(),
            start,
            end,
        }
    }

    /// Read the path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Read the start.
    #[must_use]
    pub const fn start(&self) -> usize {
        self.start
    }

    /// Read the end.
    #[must_use]
    pub const fn end(&self) -> usize {
        self.end
    }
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
    resource_id: String,
}

impl From<&str> for DescribeObjectReference {
    fn from(resource_id: &str) -> Self {
        Self {
            resource_id: resource_id.to_owned(),
        }
    }
}

impl DescribeObjectReference {
    /// Return the canonical resource ID.
    #[must_use]
    pub fn resource_id(&self) -> &str {
        &self.resource_id
    }
}

/// A named constraint within its owning table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeConstraintReference {
    /// Canonical identity of the owning table.
    owner_resource_id: String,
    /// Stored constraint name.
    name: String,
}

impl DescribeConstraintReference {
    /// Construct a named constraint reference.
    #[must_use]
    pub fn new(owner_resource_id: &str, name: &str) -> Self {
        Self {
            owner_resource_id: owner_resource_id.to_owned(),
            name: name.to_owned(),
        }
    }

    /// Return the owning table’s resource ID.
    #[must_use]
    pub fn owner_resource_id(&self) -> &str {
        &self.owner_resource_id
    }

    /// Read the name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// An unnamed inline foreign key within its owning table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeInlineForeignKeyReference {
    /// Canonical identity of the owning table.
    owner_resource_id: String,
    /// Declaration slot in the owning table.
    slot: usize,
}

impl DescribeInlineForeignKeyReference {
    /// Construct an inline foreign key reference.
    #[must_use]
    pub fn new(owner_resource_id: &str, slot: usize) -> Self {
        Self {
            owner_resource_id: owner_resource_id.to_owned(),
            slot,
        }
    }

    /// Return the owning table’s resource ID.
    #[must_use]
    pub fn owner_resource_id(&self) -> &str {
        &self.owner_resource_id
    }

    /// Read the slot.
    #[must_use]
    pub const fn slot(&self) -> usize {
        self.slot
    }
}

/// Kind-specific definition paired with its wire discriminator.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind")]
pub enum DescribeDefinition {
    /// An ordinary table.
    Table {
        /// Retained table properties.
        attributes: DescribeMetadata<DescribeTableAttributes>,
        /// Retained table children.
        children: DescribeMetadata<DescribeTableChildren>,
    },
}

/// Retained properties of a table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableAttributes {
    /// Whether the table is temporary.
    pub temporary: bool,
}

/// Retained children of a table.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableChildren {
    /// Columns in catalog order.
    pub columns: Vec<DescribeTableColumn>,
    /// Named table constraints.
    pub constraints: Vec<DescribeTableConstraint>,
}

/// A retained table column.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableColumn {
    /// Catalog column name.
    pub name: String,
    /// Retained type spelling.
    pub sql_type: Option<String>,
    /// Retained NOT NULL state.
    pub not_null: Option<bool>,
}

/// A retained named table constraint.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTableConstraint {
    /// Catalog constraint name.
    pub name: String,
    /// Constraint kind.
    pub kind: DescribeTableConstraintKind,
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

/// Description of one resolved catalog identity.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeObjectResponse {
    /// Canonical resource ID.
    resource_id: String,
    /// Source location of the CREATE statement that established the object.
    creation: DescribeMetadata<DescribeLocation>,
    /// Locations of applied ALTER statements in application order.
    alterations: DescribeMetadata<Vec<DescribeLocation>>,
    /// Kind-specific typed attributes and child definitions.
    definition: DescribeDefinition,
    /// Direct dependencies of the object.
    dependencies: DescribeMetadata<Vec<DescribeReference>>,
    /// Objects depending directly on the described object.
    dependents: DescribeMetadata<Vec<DescribeReference>>,
}

impl DescribeObjectResponse {
    /// Construct a description response.
    #[must_use]
    pub fn new(
        resource_id: &str,
        creation: DescribeMetadata<DescribeLocation>,
        alterations: DescribeMetadata<Vec<DescribeLocation>>,
        definition: DescribeDefinition,
        dependencies: DescribeMetadata<Vec<DescribeReference>>,
        dependents: DescribeMetadata<Vec<DescribeReference>>,
    ) -> Self {
        Self {
            resource_id: resource_id.to_owned(),
            creation,
            alterations,
            definition,
            dependencies,
            dependents,
        }
    }

    /// Return the canonical resource ID.
    #[must_use]
    pub fn resource_id(&self) -> &str {
        &self.resource_id
    }

    /// Return the recorded CREATE location.
    #[must_use]
    pub const fn creation(&self) -> &DescribeMetadata<DescribeLocation> {
        &self.creation
    }

    /// Return applied ALTER locations in order.
    #[must_use]
    pub const fn alterations(&self) -> &DescribeMetadata<Vec<DescribeLocation>> {
        &self.alterations
    }

    /// Return the kind-specific definition.
    #[must_use]
    pub const fn definition(&self) -> &DescribeDefinition {
        &self.definition
    }

    /// Return the direct dependencies.
    #[must_use]
    pub const fn dependencies(&self) -> &DescribeMetadata<Vec<DescribeReference>> {
        &self.dependencies
    }

    /// Return the direct dependents.
    #[must_use]
    pub const fn dependents(&self) -> &DescribeMetadata<Vec<DescribeReference>> {
        &self.dependents
    }
}

impl CollectionTraversal for DescribeObjectResponse {}
