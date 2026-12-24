//! Typed rejection reasons for ALTER FOREIGN TABLE.
use crate::{
    ast::ddl::{AlterOperation, PostgresAlterCommand},
    names::{ColumnName, FullName},
    sem::InheritanceProblem,
};
/// A rejected foreign-table operation and its bound operands.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ForeignAlterProblem {
    /// Missing target.
    #[error("relation does not exist")]
    MissingRelation,
    /// Target of the wrong relation kind.
    #[error("relation is not a foreign table")]
    WrongKind,
    /// Action rejected during binding.
    #[error("invalid foreign table action")]
    InvalidAction,
    /// Unresolved owner.
    #[error("invalid owner")]
    InvalidOwner,
    /// Rule activation on a foreign table.
    #[error("rules are not supported on foreign tables")]
    RuleActivation,
    /// Unresolved trigger selection.
    #[error("trigger activation failed")]
    TriggerActivation,
    /// Unsupported compression change.
    #[error("SET COMPRESSION is not supported on foreign tables")]
    Compression,
    /// Invalid CHECK attributes.
    #[error("invalid CHECK attribute")]
    CheckAttribute,
    /// Unsupported constraint.
    #[error("invalid constraint on foreign table")]
    Constraint,
    /// Option with no value.
    #[error("missing value for option {0}")]
    OptionValue(String),
    /// Repeated option.
    #[error("option {0} already exists")]
    DuplicateOption(String),
    /// Unknown option.
    #[error("option {0} does not exist")]
    MissingOption(String),
    /// Destination without a schema.
    #[error("missing destination schema for {0}")]
    MissingSchema(FullName),
    /// Occupied destination.
    #[error("destination {0} already exists")]
    DuplicateRelation(FullName),
    /// Unknown column.
    #[error("column {0} does not exist")]
    MissingColumn(ColumnName),
    /// Repeated column.
    #[error("column {0} already exists")]
    DuplicateColumn(ColumnName),
    /// Unknown constraint.
    #[error("constraint {0} does not exist")]
    MissingConstraint(String),
    /// Unknown parent.
    #[error("missing parent {0}")]
    MissingParent(FullName),
    /// A partition cannot independently change its inherited row or parents.
    #[error("cannot change inherited columns or parents of a foreign partition")]
    Partition,
    /// Invalid inheritance link.
    #[error("invalid inheritance change for {0}")]
    Inheritance(FullName),
    /// Invalid storage change.
    #[error("invalid storage for {0}")]
    Storage(ColumnName),
    /// Unknown storage strategy.
    #[error("invalid storage type {0}")]
    StorageType(String),
    /// Fixed-length column requiring plain storage.
    #[error("column {0} requires plain storage")]
    PlainStorage(ColumnName),
    /// Unresolved column type.
    #[error("invalid type for column {0}")]
    ColumnType(ColumnName),
    /// Rejected column declaration.
    #[error("invalid declaration for column {0}")]
    Declaration(ColumnName),
    /// Rejected conversion.
    #[error("invalid type change for {0}")]
    TypeChange(ColumnName),
    /// Column without a generation expression.
    #[error("column {0} is not generated")]
    NotGenerated(ColumnName),
    /// Invalid default assignment.
    #[error("invalid default for {0}")]
    DefaultValue(ColumnName),
    /// Invalid column attribute.
    #[error("invalid column attribute for {0}")]
    Attribute(ColumnName),
    /// Generated column and its required input.
    #[error("generated column {0} depends on {1}")]
    DependentGeneration(ColumnName, ColumnName),
    /// Column with outstanding dependencies.
    #[error("other objects depend on column {0}")]
    Dependents(ColumnName),
    /// Rejected parent and validation failure.
    #[error("invalid inheritance from {0}: {1}")]
    Parent(Box<FullName>, InheritanceProblem),
    /// Unresolved column expression.
    #[error("invalid column expression")]
    Expression,
    /// Invalid generated column.
    #[error("invalid generated expression on {0}")]
    Generation(ColumnName),
    /// Position of an invalid CHECK.
    #[error("invalid CHECK #{0}")]
    InvalidCheck(usize),
    /// Position of a conflicting CHECK.
    #[error("conflicting CHECK #{0}")]
    ConflictingCheck(usize),
    /// Operation unavailable for foreign tables.
    #[error("unsupported foreign table operation {0}")]
    Unsupported(ForeignOperation),
}
impl ForeignAlterProblem {
    pub(super) const fn missing_relation() -> Self {
        Self::MissingRelation
    }
    pub(super) const fn wrong_kind() -> Self {
        Self::WrongKind
    }
    pub(super) const fn partition() -> Self {
        Self::Partition
    }
    pub(super) const fn invalid_action() -> Self {
        Self::InvalidAction
    }
    pub(super) const fn invalid_owner() -> Self {
        Self::InvalidOwner
    }
    pub(super) const fn rule_activation() -> Self {
        Self::RuleActivation
    }
    pub(super) const fn trigger_activation() -> Self {
        Self::TriggerActivation
    }
    pub(super) const fn compression() -> Self {
        Self::Compression
    }
    pub(super) const fn check_attribute() -> Self {
        Self::CheckAttribute
    }
    pub(super) const fn constraint() -> Self {
        Self::Constraint
    }
    pub(super) fn option_value(operand: &str) -> Self {
        Self::OptionValue(operand.to_owned())
    }
    pub(super) fn duplicate_option(operand: &str) -> Self {
        Self::DuplicateOption(operand.to_owned())
    }
    pub(super) fn missing_option(operand: &str) -> Self {
        Self::MissingOption(operand.to_owned())
    }
    pub(super) fn missing_schema(operand: &FullName) -> Self {
        Self::MissingSchema(operand.clone())
    }
    pub(super) fn duplicate_relation(operand: &FullName) -> Self {
        Self::DuplicateRelation(operand.clone())
    }
    pub(crate) fn missing_column(operand: &ColumnName) -> Self {
        Self::MissingColumn(operand.clone())
    }
    pub(super) fn duplicate_column(operand: &ColumnName) -> Self {
        Self::DuplicateColumn(operand.clone())
    }
    pub(super) fn missing_constraint(operand: &str) -> Self {
        Self::MissingConstraint(operand.to_owned())
    }
    pub(super) fn missing_parent(operand: &FullName) -> Self {
        Self::MissingParent(operand.clone())
    }
    pub(super) fn inheritance(operand: &FullName) -> Self {
        Self::Inheritance(operand.clone())
    }
    pub(super) fn storage(operand: &ColumnName) -> Self {
        Self::Storage(operand.clone())
    }
    pub(super) fn storage_type(operand: &str) -> Self {
        Self::StorageType(operand.to_owned())
    }
    pub(super) fn plain_storage(operand: &ColumnName) -> Self {
        Self::PlainStorage(operand.clone())
    }
    pub(super) fn column_type(operand: &ColumnName) -> Self {
        Self::ColumnType(operand.clone())
    }
    pub(super) fn declaration(operand: &ColumnName) -> Self {
        Self::Declaration(operand.clone())
    }
    pub(crate) fn type_change(operand: &ColumnName) -> Self {
        Self::TypeChange(operand.clone())
    }
    pub(crate) fn not_generated(operand: &ColumnName) -> Self {
        Self::NotGenerated(operand.clone())
    }
    pub(crate) fn default_value(operand: &ColumnName) -> Self {
        Self::DefaultValue(operand.clone())
    }
    pub(crate) fn attribute(operand: &ColumnName) -> Self {
        Self::Attribute(operand.clone())
    }
    pub(super) fn dependent_generation(operand: &ColumnName, input: &ColumnName) -> Self {
        Self::DependentGeneration(operand.clone(), input.clone())
    }
    pub(super) fn dependents(operand: &ColumnName) -> Self {
        Self::Dependents(operand.clone())
    }
    pub(super) fn parent(name: &FullName, reason: InheritanceProblem) -> Self {
        Self::Parent(Box::new(name.clone()), reason)
    }
    pub(in crate::sem) const fn expression() -> Self {
        Self::Expression
    }
    pub(in crate::sem) fn generation(name: &ColumnName) -> Self {
        Self::Generation(name.clone())
    }
    pub(in crate::sem) const fn invalid_check(index: usize) -> Self {
        Self::InvalidCheck(index)
    }
    pub(in crate::sem) const fn conflicting_check(index: usize) -> Self {
        Self::ConflictingCheck(index)
    }
    pub(super) fn unsupported(command: &PostgresAlterCommand) -> Self {
        Self::Unsupported(ForeignOperation(command.operation()))
    }
}
/// The parsed operation retained for an unsupported foreign alteration.
#[derive(Debug, Clone)]
pub struct ForeignOperation(AlterOperation);
impl std::fmt::Display for ForeignOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.0)
    }
}
