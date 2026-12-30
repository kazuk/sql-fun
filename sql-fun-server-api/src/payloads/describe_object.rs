//! Shared description envelope for schema catalog objects.

mod access_method;
mod aggregate;
mod cast;
mod extension;
mod foreign_data_wrapper;
mod foreign_server;
mod function;
mod index;
mod operator;
mod operator_class;
mod operator_family;
mod operator_family_member;
mod privilege;
mod rule;
mod schema;
mod schema_member;
mod sequence;
mod table;
mod tablespace;
mod text_search_dictionary;
mod text_search_template;
mod trigger;
mod type_definition;
mod view;

pub use self::{
    access_method::{
        DescribeAccessMethodAttributes, DescribeAccessMethodDefinition, DescribeAccessMethodKind,
    },
    aggregate::{
        DescribeAggregateAttributes, DescribeAggregateDefinition, DescribeAggregateSupport,
    },
    cast::{
        DescribeCastAttributes, DescribeCastBuiltinFunction, DescribeCastContext,
        DescribeCastDefinition, DescribeCastMethod, DescribeCastSchemaFunction,
    },
    extension::{
        DescribeExtensionAttributes, DescribeExtensionDeclaration, DescribeExtensionDefinition,
    },
    foreign_data_wrapper::{
        DescribeFdwOption, DescribeFdwRoutine, DescribeForeignDataWrapperAttributes,
        DescribeForeignDataWrapperDefinition,
    },
    foreign_server::{DescribeForeignServerAttributes, DescribeForeignServerDefinition},
    function::{
        DescribeFunctionAttributes, DescribeFunctionColumn, DescribeFunctionDefinition,
        DescribeFunctionMode, DescribeFunctionParallelSafety, DescribeFunctionParameter,
        DescribeFunctionVolatility, DescribeProcedureAttributes, DescribeProcedureDefinition,
    },
    index::{
        DescribeIndexAttributes, DescribeIndexChildren, DescribeIndexDefinition,
        DescribeIndexElement, DescribeIndexEntry, DescribeIndexOrder, DescribeIndexSettings,
        DescribeIndexStatisticsTarget, DescribeIndexStorageValue,
    },
    operator::{
        DescribeOperatorAttributes, DescribeOperatorDefinition, DescribeOperatorEstimator,
        DescribeOperatorSettings,
    },
    operator_class::{DescribeOperatorClassAttributes, DescribeOperatorClassDefinition},
    operator_family::{DescribeOperatorFamilyAttributes, DescribeOperatorFamilyDefinition},
    operator_family_member::{DescribeOperatorFamilyMember, DescribeOperatorFamilyMemberKind},
    privilege::{
        DescribeDeclaredPrivilege, DescribePrivilegeDeclaration, DescribePrivilegeOperation,
        DescribePrivilegeRole, DescribeRevokeOptions,
    },
    rule::{
        DescribeRuleAction, DescribeRuleActivation, DescribeRuleAttributes, DescribeRuleDefinition,
        DescribeRuleEvent,
    },
    schema::{DescribeSchemaAttributes, DescribeSchemaDefinition},
    schema_member::{
        DescribeCollationAttributes, DescribeCollationDefinition, DescribeConversionAttributes,
        DescribeConversionDefinition, DescribeTextSearchConfigurationAttributes,
        DescribeTextSearchConfigurationDefinition, DescribeTextSearchParserAttributes,
        DescribeTextSearchParserDefinition,
    },
    sequence::{DescribeSequenceAttributes, DescribeSequenceDefinition},
    table::{
        DescribeCheckConstraint, DescribeColumnDeclaration, DescribeColumnStatistics,
        DescribeExclusionConstraint, DescribeForeignKeyAction, DescribeForeignKeyActions,
        DescribeForeignKeyConstraint, DescribeForeignKeyMatch, DescribeForeignKeyOptions,
        DescribeGeneratedColumn, DescribeKeyConstraint, DescribeNullabilityConstraint,
        DescribeReplicaIdentity, DescribeTableAttributes, DescribeTableChildren,
        DescribeTableColumn, DescribeTableConstraint, DescribeTableConstraintKind,
        DescribeTableDefinition, DescribeTableLinks, DescribeTablePartitioning,
        DescribeTableRowSecurity, DescribeTableStorage,
    },
    tablespace::{DescribeTablespaceAttributes, DescribeTablespaceDefinition},
    text_search_dictionary::{
        DescribeTextSearchDictionaryAttributes, DescribeTextSearchDictionaryDefinition,
    },
    text_search_template::{
        DescribeTextSearchTemplateAttributes, DescribeTextSearchTemplateDefinition,
    },
    trigger::{
        DescribeTriggerActivation, DescribeTriggerAttributes, DescribeTriggerChildren,
        DescribeTriggerColumn, DescribeTriggerCommand, DescribeTriggerConstraint,
        DescribeTriggerDefinition, DescribeTriggerEvent, DescribeTriggerEventKind,
        DescribeTriggerFlags, DescribeTriggerFunction, DescribeTriggerGranularity,
        DescribeTriggerTiming, DescribeTriggerTransition,
    },
    type_definition::{
        DescribeArrayType, DescribeBaseType, DescribeBuiltinType, DescribeCompositeFields,
        DescribeDomainType, DescribeEnumLabels, DescribePhysicalTypeLayout,
        DescribePhysicalTypeProperties, DescribeRelationRowType, DescribeTypeAttributes,
        DescribeTypeChildren, DescribeTypeCollation, DescribeTypeDefinition, DescribeTypeField,
        DescribeTypeForm, DescribeTypeStorage,
    },
    view::{
        DescribeMaterializedViewAttributes, DescribeMaterializedViewDefinition,
        DescribeViewAttributes, DescribeViewCheckOption, DescribeViewColumn,
        DescribeViewDefinition, DescribeViewOption, DescribeViewQuery,
    },
};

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
    /// A column within its owning relation.
    Column(DescribeColumnReference),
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

/// A named column within its owning relation.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeColumnReference {
    /// Canonical identity of the owning relation.
    owner_resource_id: String,
    /// Stored column name.
    name: String,
}

impl DescribeColumnReference {
    /// Construct a named column reference.
    #[must_use]
    pub fn new(owner_resource_id: &str, name: &str) -> Self {
        Self {
            owner_resource_id: owner_resource_id.to_owned(),
            name: name.to_owned(),
        }
    }

    /// Return the owning relation’s resource ID.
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

/// A semantic type reference and its retained declaration modifiers.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
pub struct DescribeTypeReference {
    resource_id: Option<String>,
    display: String,
    array: Option<bool>,
    modifiers: Option<Vec<String>>,
    encoded_modifier: Option<i32>,
}

impl DescribeTypeReference {
    /// Construct a reference using the catalog identity and declaration metadata.
    #[must_use]
    pub const fn new(
        resource_id: Option<String>,
        display: String,
        array: Option<bool>,
        modifiers: Option<Vec<String>>,
        encoded_modifier: Option<i32>,
    ) -> Self {
        Self {
            resource_id,
            display,
            array,
            modifiers,
            encoded_modifier,
        }
    }

    /// Exact ID of the catalog type, if resolvable.
    #[must_use]
    pub fn resource_id(&self) -> Option<&str> {
        self.resource_id.as_deref()
    }

    /// Display spelling of the retained type.
    #[must_use]
    pub fn display(&self) -> &str {
        &self.display
    }

    /// Retained array status.
    #[must_use]
    pub const fn array(&self) -> Option<bool> {
        self.array
    }

    /// Encoded modifier retained by semantic type analysis.
    #[must_use]
    pub const fn encoded_modifier(&self) -> Option<i32> {
        self.encoded_modifier
    }

    /// Ordered modifier arguments, where a declaration is retained.
    #[must_use]
    pub fn modifiers(&self) -> Option<&[String]> {
        self.modifiers.as_deref()
    }
}

/// Kind-specific definition paired with its wire discriminator.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Serialize, ::serde::Deserialize)]
#[serde(tag = "kind")]
pub enum DescribeDefinition {
    /// An ordinary table.
    Table(DescribeTableDefinition),
    /// A PostgreSQL rewrite rule.
    Rule(DescribeRuleDefinition),
    /// A PostgreSQL or SQLite trigger.
    Trigger(DescribeTriggerDefinition),
    /// A PostgreSQL materialized view.
    MaterializedView(DescribeMaterializedViewDefinition),
    /// An ordinary view.
    View(DescribeViewDefinition),
    /// An aggregate overload.
    Aggregate(DescribeAggregateDefinition),
    /// A procedure overload.
    Procedure(DescribeProcedureDefinition),
    /// A function overload.
    Function(DescribeFunctionDefinition),
    /// An operator class scoped to an index access method.
    OperatorClass(DescribeOperatorClassDefinition),
    /// An operator family scoped to an index access method.
    OperatorFamily(DescribeOperatorFamilyDefinition),
    /// An exact operator overload.
    Operator(DescribeOperatorDefinition),
    /// A declared conversion between two types.
    Cast(DescribeCastDefinition),
    /// A PostgreSQL collation.
    Collation(DescribeCollationDefinition),
    /// A PostgreSQL encoding conversion.
    Conversion(DescribeConversionDefinition),
    /// A PostgreSQL text search parser.
    TextSearchParser(DescribeTextSearchParserDefinition),
    /// A PostgreSQL text search configuration.
    TextSearchConfiguration(DescribeTextSearchConfigurationDefinition),
    /// A PostgreSQL text search dictionary.
    TextSearchDictionary(DescribeTextSearchDictionaryDefinition),
    /// A PostgreSQL text search template.
    TextSearchTemplate(DescribeTextSearchTemplateDefinition),
    /// A schema definition.
    Schema(DescribeSchemaDefinition),
    /// A database-wide access method.
    AccessMethod(DescribeAccessMethodDefinition),
    /// PostgreSQL tablespace definition.
    Tablespace(DescribeTablespaceDefinition),
    /// A database-wide extension.
    Extension(DescribeExtensionDefinition),
    /// A database-wide foreign data wrapper.
    ForeignDataWrapper(DescribeForeignDataWrapperDefinition),
    /// A database-wide foreign server.
    ForeignServer(DescribeForeignServerDefinition),
    /// A sequence.
    Sequence(DescribeSequenceDefinition),
    /// Retained index definition.
    Index(DescribeIndexDefinition),
    /// A catalog type.
    Type(DescribeTypeDefinition),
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
