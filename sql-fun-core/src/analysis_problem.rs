//! Presentation-neutral SQL analysis diagnostics.

mod alter_column;
mod array;
mod call_argument;
mod check;
mod collate;
mod conversion;
mod creation;
mod delete;
mod distinct;
mod drop_conversion;
mod drop_extension;
mod drop_foreign_data_wrapper;
mod drop_index;
mod drop_schema;
mod drop_sequence;
mod drop_table;
mod drop_type;
mod engine_version;
mod facts;
mod foreign_data_wrapper;
mod foreign_server;
mod index;
mod insert;
mod lint;
mod membership;
mod message;
mod min_max;
mod name_resolution;
mod overload_resolution;
mod ownership;
mod parameter_constraint;
mod query;
mod rule;
mod sequence;
mod serial;
mod table_function;
mod table_sample;
mod tablespace;
mod trigger;
mod truth_test;
mod update;
mod user_mapping;
mod values;
mod view;

pub use self::{
    alter_column::{AlterColumnProblem, ColumnAttributeProblem, ColumnDropDependency},
    array::ArrayProblem,
    call_argument::CallArgumentProblem,
    check::CheckProblem,
    collate::CollateProblem,
    conversion::{ConversionProblem, DuplicateDefaultConversion},
    creation::CreationProblem,
    delete::{CursorNameProblem, CursorTargetMismatchProblem, DeleteProblem, DeleteProblemKind},
    distinct::DistinctProblem,
    drop_conversion::DropConversionProblem,
    drop_extension::DropExtensionProblem,
    drop_foreign_data_wrapper::DropForeignDataWrapperProblem,
    drop_index::DropIndexProblem,
    drop_schema::DropSchemaProblem,
    drop_sequence::DropSequenceProblem,
    drop_table::DropTableProblem,
    drop_type::DropTypeProblem,
    engine_version::EngineVersionProblem,
    facts::{
        ArgumentBindingCollection, ExpressionList, OperatorDefinition, OperatorSignature,
        OptionalExpression, SemScalarExpr, TypeList,
    },
    foreign_data_wrapper::{FdwRoutineKind, ForeignDataWrapperFailure, ForeignDataWrapperProblem},
    foreign_server::{ForeignServerFailure, ForeignServerProblem},
    index::{IndexProblem, IndexProblemKind},
    insert::{InsertProblem, InsertProblemKind},
    lint::{LintProblem, LintTarget},
    membership::MembershipProblem,
    min_max::MinMaxProblem,
    name_resolution::{DomainBaseTypeNameNotFound, FunctionNotFound, NameResolution},
    overload_resolution::OverloadResolution,
    ownership::OwnershipProblem,
    parameter_constraint::{ParameterBindingAmbiguity, ParameterConstraintProblem},
    query::{DocumentProblem, QueryProblem},
    rule::{RuleDefinitionProblem, RuleProblem},
    sequence::SequenceProblem,
    serial::SerialProblem,
    table_function::TableFunctionProblem,
    table_sample::TableSampleProblem,
    tablespace::{InvalidTablespaceOptionValue, TablespaceProblem},
    trigger::TriggerProblem,
    truth_test::TruthTestProblem,
    update::{UpdateProblem, UpdateProblemKind},
    user_mapping::UserMappingProblem,
    values::{
        AExprKind, AliasName, ColumnName, CteName, DebugName, DefElemKey, DiagnosticLabel,
        DiagnosticMessageFragment, DiagnosticMetadata, DiagnosticSeverity, FullName, Kind,
        OperatorName, OwnershipIdentity, OwnershipLookup, RuleIdentity, StringSpan, TableName,
        TriggerIdentity, TypeDefinition, TypeName, TypeReference, ViewName,
    },
    view::ViewProblem,
};
/// Explanatory text available for every semantic diagnostic, without source labels.
pub trait DiagnosticMessage {
    /// Describe the problem using the facts retained by its semantic payload.
    fn diagnostic_message(&self) -> String;

    /// Message fragments in display order, retaining identifier domain types.
    fn diagnostic_fragments(&self) -> Vec<DiagnosticMessageFragment<'_>> {
        vec![DiagnosticMessageFragment::Text(self.diagnostic_message())]
    }
}

fn fragments_text(fragments: &[DiagnosticMessageFragment<'_>]) -> String {
    fragments
        .iter()
        .map(DiagnosticMessageFragment::as_str)
        .collect()
}
/// Why a resolved constraint cannot accept an ALTER TABLE operation.
#[derive(Debug, Clone, Copy, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum AlterConstraintReason {
    /// Inheritance requires renaming the entire hierarchy.
    InheritedRename,
    /// The new name is already in use.
    RenameCollision,
    /// The constraint is not a foreign key.
    Deferrability,
    /// The constraint kind cannot be validated.
    ValidationKind,
    /// The constraint is not enforced.
    NotEnforced,
    /// A registered dependent requires CASCADE.
    DependentObjects,
}

impl AlterConstraintReason {
    const fn message(self) -> &'static str {
        match self {
            Self::InheritedRename => {
                "rename the inherited constraint on the parent and all descendants"
            }
            Self::RenameCollision => "constraint name already exists",
            Self::Deferrability => "deferrability can only be changed for foreign keys",
            Self::ValidationKind => "this constraint kind cannot be validated",
            Self::DependentObjects => "dependent objects require CASCADE",
            Self::NotEnforced => "a NOT ENFORCED constraint cannot be validated",
        }
    }
}

/// A failed privilege lookup or applicability check.
#[derive(Debug, Clone, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum PrivilegeProblem {
    /// Named role absent from the catalog.
    MissingRole(String),
    /// PUBLIC used where a regular role is required.
    PublicNotAllowed,
    /// A role membership target has a column list.
    GrantedRoleColumns(String),
    /// A relation is absent.
    MissingRelation(FullName),
    /// A schema selector is absent.
    MissingSchema(String),
    /// Target spelling cannot be represented as a PostgreSQL OID.
    InvalidLargeObjectId(String),
    /// No catalog definition is available for this class of targets.
    UnsupportedTargets(UnsupportedPrivilegeTargets),
    /// No catalog target matches the identity and signature.
    MissingTarget(OwnershipIdentity),
    /// Multiple catalog targets match an omitted signature.
    AmbiguousTarget(Vec<OwnershipIdentity>),
    /// The target exists under an incompatible object kind.
    InvalidTargetKind(OwnershipIdentity),
    /// A routine signature contains unresolved argument types.
    MissingArgumentTypes(MissingPrivilegeArgumentTypes),
    /// Privilege incompatible with a target class.
    InvalidPrivilege(InvalidObjectPrivilege),
    /// Array types do not have independent privileges.
    ArrayTarget(OwnershipIdentity),
    /// Column absent from the exact target relation.
    MissingColumn(MissingPrivilegeColumn),
    /// Unavailable or repeated membership option.
    MembershipOption(String),
}

/// Data retained by the `UnsupportedTargets` privilege diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct UnsupportedPrivilegeTargets {
    target_kind: String,
    targets: Vec<String>,
}

impl UnsupportedPrivilegeTargets {
    /// The retained target kind.
    #[must_use]
    pub fn target_kind(&self) -> &str {
        &self.target_kind
    }

    /// The retained targets.
    #[must_use]
    pub fn targets(&self) -> &[String] {
        &self.targets
    }
}

/// Data retained by the `MissingArgumentTypes` privilege diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct MissingPrivilegeArgumentTypes {
    target: OwnershipIdentity,
    types: Vec<FullName>,
}

impl MissingPrivilegeArgumentTypes {
    /// The retained target.
    #[must_use]
    pub const fn target(&self) -> &OwnershipIdentity {
        &self.target
    }

    /// The retained types.
    #[must_use]
    pub fn types(&self) -> &[FullName] {
        &self.types
    }
}

/// Data retained by the `InvalidPrivilege` privilege diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct InvalidObjectPrivilege {
    privilege: String,
    target_kind: String,
}

impl InvalidObjectPrivilege {
    /// The retained privilege.
    #[must_use]
    pub fn privilege(&self) -> &str {
        &self.privilege
    }

    /// The retained target kind.
    #[must_use]
    pub fn target_kind(&self) -> &str {
        &self.target_kind
    }
}

/// Data retained by the `MissingColumn` privilege diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct MissingPrivilegeColumn {
    target: OwnershipIdentity,
    column: ColumnName,
}

impl MissingPrivilegeColumn {
    /// The retained target.
    #[must_use]
    pub const fn target(&self) -> &OwnershipIdentity {
        &self.target
    }

    /// The retained column.
    #[must_use]
    pub const fn column(&self) -> &ColumnName {
        &self.column
    }
}

impl PrivilegeProblem {
    /// Construct an invalid large-object identifier diagnostic.
    #[must_use]
    pub fn invalid_large_object_id(id: &str) -> Self {
        Self::InvalidLargeObjectId(id.to_owned())
    }

    /// Construct the `UnsupportedTargets` privilege diagnostic.
    #[must_use]
    pub fn unsupported_targets(target_kind: &str, targets: &[String]) -> Self {
        Self::UnsupportedTargets(UnsupportedPrivilegeTargets {
            target_kind: target_kind.to_owned(),
            targets: targets.to_vec(),
        })
    }

    /// Construct the `MissingArgumentTypes` privilege diagnostic.
    #[must_use]
    pub fn missing_argument_types(target: &OwnershipIdentity, types: &[FullName]) -> Self {
        Self::MissingArgumentTypes(MissingPrivilegeArgumentTypes {
            target: target.clone(),
            types: types.to_vec(),
        })
    }

    /// Construct the `InvalidPrivilege` privilege diagnostic.
    #[must_use]
    pub fn invalid_privilege(privilege: &str, target_kind: &str) -> Self {
        Self::InvalidPrivilege(InvalidObjectPrivilege {
            privilege: privilege.to_owned(),
            target_kind: target_kind.to_owned(),
        })
    }

    /// Construct the `MissingColumn` privilege diagnostic.
    #[must_use]
    pub fn missing_column(target: &OwnershipIdentity, column: &ColumnName) -> Self {
        Self::MissingColumn(MissingPrivilegeColumn {
            target: target.clone(),
            column: column.clone(),
        })
    }
}

impl DiagnosticMessage for PrivilegeProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::MissingRole(name) => format!("role does not exist: {name}"),
            Self::PublicNotAllowed => "PUBLIC is not allowed in this role position".to_owned(),
            Self::GrantedRoleColumns(name) => format!("invalid granted role: {name}"),
            Self::MissingRelation(name) => format!("relation does not exist: {name}"),
            Self::MissingSchema(name) => format!("schema does not exist: {name}"),
            Self::InvalidLargeObjectId(id) => format!("invalid large object OID: {id}"),
            Self::UnsupportedTargets(problem) => {
                let target_kind = problem.target_kind();
                format!("analysis catalog does not contain {target_kind} privilege targets")
            }
            Self::MissingTarget(target) => format!("privilege target does not exist: {target}"),
            Self::AmbiguousTarget(targets) => {
                let candidates = targets
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "privilege target is ambiguous; specify an argument signature; candidates: {candidates}"
                )
            }
            Self::InvalidTargetKind(target) => {
                format!("privilege target is not an object of the requested kind: {target}")
            }
            Self::MissingArgumentTypes(problem) => {
                let target = problem.target();
                let names = problem
                    .types()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("argument type not found for privilege target {target}: {names}")
            }
            Self::InvalidPrivilege(problem) => format!(
                "privilege {} is invalid for {}",
                problem.privilege(),
                problem.target_kind()
            ),
            Self::ArrayTarget(target) => {
                format!("cannot declare privileges on array target {target}")
            }
            Self::MissingColumn(problem) => {
                format!(
                    "column {} does not exist on {}",
                    problem.column(),
                    problem.target()
                )
            }
            Self::MembershipOption(name) => format!("invalid role membership option: {name}"),
        }
    }
}

/// An unresolved SQL operation requiring an unsupported candidate search.
#[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct InferenceCandidateSpaceProblem {
    operation: String,
}

/// Reason PostgreSQL cannot apply a replica-identity action.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum ReplicaIdentityProblem {
    /// The target must be a supported relation.
    InvalidTarget,
    /// Phase-ordered composition with another ALTER operation is unsupported.
    MixedOperationsUnsupported,
    /// The requested index does not exist in the target schema.
    MissingIndex,
    /// The named object exists but is not an index.
    NotAnIndex,
    /// The index belongs to a different relation.
    WrongIndexOwner,
    /// The index is not unique.
    NonuniqueIndex,
    /// The index's uniqueness constraint is deferrable.
    DeferrableIndex,
    /// The index contains an expression key.
    ExpressionIndex,
    /// The index is partial.
    PartialIndex,
    /// An index key is nullable.
    NullableKey,
}

impl ReplicaIdentityProblem {
    /// The target relation is unsuitable.
    #[must_use]
    pub const fn invalid_target() -> Self {
        Self::InvalidTarget
    }

    /// Composition with another ALTER operation is unsupported.
    #[must_use]
    pub const fn mixed_operations_unsupported() -> Self {
        Self::MixedOperationsUnsupported
    }

    /// The named index is absent.
    #[must_use]
    pub const fn missing_index() -> Self {
        Self::MissingIndex
    }

    /// The named object is not an index.
    #[must_use]
    pub const fn not_an_index() -> Self {
        Self::NotAnIndex
    }

    /// The index belongs to a different relation.
    #[must_use]
    pub const fn wrong_index_owner() -> Self {
        Self::WrongIndexOwner
    }

    /// The index is not unique.
    #[must_use]
    pub const fn nonunique_index() -> Self {
        Self::NonuniqueIndex
    }

    /// The index is deferrable.
    #[must_use]
    pub const fn deferrable_index() -> Self {
        Self::DeferrableIndex
    }

    /// The index contains an expression key.
    #[must_use]
    pub const fn expression_index() -> Self {
        Self::ExpressionIndex
    }

    /// The index is partial.
    #[must_use]
    pub const fn partial_index() -> Self {
        Self::PartialIndex
    }

    /// A key column is nullable.
    #[must_use]
    pub const fn nullable_key() -> Self {
        Self::NullableKey
    }

    const fn message(self) -> &'static str {
        match self {
            Self::InvalidTarget => {
                "requires an existing relation of a kind supported by this ALTER statement"
            }
            Self::MixedOperationsUnsupported => {
                "replica identity combined with other alterations is unsupported (#1382)"
            }
            Self::MissingIndex => "index does not exist",
            Self::NotAnIndex => "named relation is not an index",
            Self::WrongIndexOwner => "index belongs to another relation",
            Self::NonuniqueIndex => "index is not unique",
            Self::DeferrableIndex => "index uniqueness is deferrable",
            Self::ExpressionIndex => "index contains an expression key",
            Self::PartialIndex => "index is partial",
            Self::NullableKey => "index has a nullable key column",
        }
    }
}

/// A malformed constant PostgreSQL OID alias input.
#[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct OidAliasLiteralProblem {
    /// SQL cast target.
    target: String,
    /// Literal contents.
    literal: String,
}

/// Identity of a failed CALL target, independent of diagnostic presentation.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum ProcedureCallFailure {
    /// No routine was visible.
    Missing(FullName),
    /// The best matching routine was a function.
    WrongKind(FullName),
    /// No matching signature.
    InvalidArguments(FullName),
    /// Several overloads tied.
    Ambiguous(FullName),
}

impl ProcedureCallFailure {
    /// Missing target.
    pub fn missing(name: impl Into<FullName>) -> Self {
        Self::Missing(name.into())
    }
    /// Wrong routine kind.
    pub fn wrong_kind(name: impl Into<FullName>) -> Self {
        Self::WrongKind(name.into())
    }
    /// Incompatible arguments.
    pub fn invalid_arguments(name: impl Into<FullName>) -> Self {
        Self::InvalidArguments(name.into())
    }
    /// Ambiguous call.
    pub fn ambiguous(name: impl Into<FullName>) -> Self {
        Self::Ambiguous(name.into())
    }

    fn message(&self) -> String {
        match self {
            Self::Missing(name) => format!("Procedure {name} does not exist"),
            Self::WrongKind(name) => format!("{name} is not a procedure"),
            Self::InvalidArguments(name) => {
                format!("No matching procedure for the supplied arguments to {name}")
            }
            Self::Ambiguous(name) => format!("Procedure call {name} is ambiguous"),
        }
    }
}

#[cfg(test)]
mod procedure_call_tests {
    use crate::analysis_problem::{AnalysisProblem, FullName, ProcedureCallFailure, StringSpan};

    #[test]
    fn diagnostic_retains_kind_target_and_location() {
        let target = FullName::new("sales.invoice");
        let span = Some(StringSpan::new(5, 13));
        for failure in [
            ProcedureCallFailure::missing(&target),
            ProcedureCallFailure::wrong_kind(&target),
            ProcedureCallFailure::invalid_arguments(&target),
            ProcedureCallFailure::ambiguous(&target),
        ] {
            let problem = AnalysisProblem::procedure_call(failure.clone(), span);
            let payload = ::serde_json::to_value(&problem).unwrap();
            let AnalysisProblem::ProcedureCall(restored, location) =
                ::serde_json::from_value(payload).unwrap()
            else {
                panic!("expected CALL diagnostic")
            };
            assert_eq!(restored, failure);
            assert_eq!(location, span);
        }
    }
}

/// Semantic analysis problems
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum AnalysisProblem {
    /// Row-security actions were requested through a non-table ALTER statement.
    RowSecurityRequiresTable,
    /// A replica-identity operation failed relation or index validation.
    ReplicaIdentity(FullName, ReplicaIdentityProblem),
    /// Project lint finding or configuration warning.
    Lint(LintProblem),
    /// An invalid CHECK constraint definition.
    Check(CheckProblem),
    /// Contradictory explicit nullability declarations.
    ColumnNullabilityConflict(TableName, ColumnName),
    /// A primary key overrides an explicit NULL declaration.
    PrimaryKeyOverridesNull(TableName, ColumnName),
    /// An invalid serial column declaration.
    Serial(SerialProblem),
    /// A PostgreSQL sequence validation failure.
    Sequence(SequenceProblem),
    /// Syntax is unavailable on the explicitly selected engine version.
    IncompatibleEngineVersion(EngineVersionProblem),

    /// SQL analysis could not establish a finalized parameter type.
    ParameterTypeUnresolved(ParameterBindingAmbiguity),
    /// Inference would need an unsupported catalog-wide candidate search.
    /// This reports an analysis limitation, not invalid SQL.
    InferenceCandidateSpaceUnsupported(InferenceCandidateSpaceProblem),
    /// Malformed operator-name components.
    OperatorNameSyntax(Vec<String>),
    /// A `PostgreSQL` operator reference has database qualification.
    CrossDatabaseOperatorReference(Vec<String>),
    /// Input could not be parsed, realized, hinted, analyzed, or deparsed.
    QueryAnalysis(QueryAnalysisProblem),
    /// An ANALYZE target is absent from the SQLite catalog.
    SqliteAnalyzeTargetMissing(FullName),
    /// A REINDEX target does not exist.
    SqliteReindexTargetMissing(FullName),
    /// A named OPTIMIZE INDEX target does not exist.
    TursoOptimizeIndexMissing(FullName),
    /// OPTIMIZE INDEX requires the Turso engine.
    TursoOptimizeIndexRequired,
    /// An explicitly named SQLite maintenance database is absent.
    SqliteMaintenanceDatabaseMissing(String),
    /// A VACUUM INTO destination is statically known to be non-text.
    SqliteVacuumDestinationNotText,
    /// Invalid ARRAY constructor typing.
    Array(ArrayProblem),
    /// A constant PostgreSQL OID alias input is syntactically invalid.
    InvalidOidAliasLiteral(OidAliasLiteralProblem),
    /// Invalid boolean input to a truth predicate.
    TruthTest(TruthTestProblem),
    /// Explicit COLLATE binding or operand applicability failed.
    Collate(CollateProblem),
    /// TABLESAMPLE binding or validation failed.
    TableSample(TableSampleProblem),
    /// Invalid null-safe distinctness predicate.
    Distinct(DistinctProblem),
    /// Invalid membership predicate.
    Membership(MembershipProblem),
    /// Invalid index alteration or a statistics warning.
    Index(IndexProblem),
    /// An ALTER COLUMN binding or attribute is invalid.
    AlterColumn(ColumnAttributeProblem),
    /// Invalid `PostgreSQL` GREATEST/LEAST common type or comparison capability.
    MinMax(MinMaxProblem),
    /// A function invocation has an invalid argument order or repeated name.
    CallArgument(CallArgumentProblem),
    /// A creation conflicts with an existing catalog identity.
    Creation(CreationProblem),
    /// A dependent view prevents DROP FUNCTION.
    DropFunctionDependency(FullName),
    /// A dependency prevents DROP PROCEDURE.
    DropProcedureDependency,
    /// A PostgreSQL DROP TYPE or DROP DOMAIN validation failure.
    DropType(DropTypeProblem),
    /// A PostgreSQL table removal diagnostic.
    DropTable(DropTableProblem),
    /// A PostgreSQL extension removal diagnostic.
    DropExtension(DropExtensionProblem),
    /// A PostgreSQL foreign-data wrapper removal diagnostic.
    DropForeignDataWrapper(DropForeignDataWrapperProblem),
    /// A PostgreSQL conversion removal was rejected.
    DropConversion(DropConversionProblem),
    /// A PostgreSQL index removal diagnostic.
    DropIndex(DropIndexProblem),
    /// A PostgreSQL schema removal diagnostic.
    DropSchema(DropSchemaProblem),
    /// An ALTER FUNCTION attribute was specified more than once.
    AlterFunctionDuplicateAttribute,
    /// A procedure security attribute was specified more than once.
    AlterProcedureDuplicateAttribute,
    /// Invalid rule definition.
    Rule(RuleProblem),
    /// Invalid foreign-data wrapper declaration.
    ForeignDataWrapper(ForeignDataWrapperProblem),
    /// Invalid foreign server declaration.
    InvalidForeignServer(ForeignServerProblem),
    /// A rejected user mapping operation.
    InvalidUserMapping(UserMappingProblem),
    /// A rejected PostgreSQL base type definition.
    InvalidBaseType(BaseTypeProblem),
    /// A function declaration has an invalid signature.
    InvalidFunctionSignature(FunctionSignatureProblem),
    /// A CREATE OPERATOR declaration cannot be applied.
    InvalidOperatorDeclaration(String, Option<StringSpan>),
    /// Invalid PostgreSQL text search template declaration.
    InvalidTextSearchTemplate(String, Option<StringSpan>),
    /// Invalid PostgreSQL text search parser declaration.
    InvalidTextSearchParser(String, Option<StringSpan>),
    /// Invalid PostgreSQL encoding conversion declaration.
    InvalidConversionDeclaration(ConversionProblem, Option<StringSpan>),
    /// Invalid PostgreSQL text search configuration declaration.
    InvalidTextSearchConfiguration(String, Option<StringSpan>),
    /// Invalid PostgreSQL text search dictionary declaration.
    InvalidTextSearchDictionary(String, Option<StringSpan>),
    /// A CREATE CAST declaration cannot be applied.
    InvalidCastDeclaration(String, Option<StringSpan>),
    /// A binary cast declaration whose runtime compatibility was not verified.
    UnverifiedBinaryCastCompatibility(Option<StringSpan>),
    /// Invalid PostgreSQL language declaration.
    InvalidLanguageDeclaration(String, Option<StringSpan>),
    /// A domain cast is recorded but ignored by PostgreSQL coercion.
    IgnoredDomainCast(String, Option<StringSpan>),
    /// PostgreSQL CALL target resolution failed.
    ProcedureCall(ProcedureCallFailure, Option<StringSpan>),
    /// PostgreSQL DO has an opaque body with no modeled catalog effects.
    OpaqueDoBody(Option<StringSpan>),
    /// ALTER OWNER target or role lookup failed.
    Ownership(OwnershipProblem),
    /// Invalid or unresolved PostgreSQL privilege declaration.
    Privilege(PrivilegeProblem),
    /// Invalid trigger semantics.
    Trigger(TriggerProblem),
    /// A view declaration or catalog capability violation.
    View(ViewProblem),
    /// A violation of INSERT semantic rules.
    Insert(InsertProblem),
    /// A violation of DELETE semantic rules.
    Delete(DeleteProblem),
    /// A violation of UPDATE semantic rules.
    Update(UpdateProblem),
    /// A structured SELECT clause violation.
    Query(QueryProblem),
    /// Invalid table-function output declarations.
    TableFunction(TableFunctionProblem),
    /// SQL-derived parameter requirements cannot be reconciled.
    ParameterConstraint(ParameterConstraintProblem),
    /// Name resolution problems
    NameResolution(NameResolution),
    /// Overload resolution problems
    OverloadResolution(OverloadResolution),

    /// An omitted foreign-key column list requires a referenced primary key.
    ForeignKeyReferencedPrimaryKeyMissing(TableName),
    /// More than one index can support the foreign key.
    ForeignKeySupportingIndexAmbiguous(TableName),
    /// An inline foreign key cannot reference a composite primary key.
    InlineForeignKeyTargetArity(TableName),
    /// A foreign key requires immediate uniqueness enforcement.
    ForeignKeyTargetNotImmediate(TableName),
    /// No unique key supports the foreign key’s referenced columns.
    ForeignKeyTargetNotUnique(TableName),
    /// A PERIOD foreign key has no matching WITHOUT OVERLAPS target key.
    ForeignKeyTemporalKeyMissing(TableName),
    /// A temporal key period column has an incompatible type.
    TemporalPeriodType(ColumnName),
    /// A WITHOUT OVERLAPS key must contain an equality column.
    TemporalKeyTooShort,
    /// Invalid ALTER TABLE constraint operation.
    AlterConstraintInvalid(String, AlterConstraintReason),
    /// Invalid ALTER TABLE constraint operation.
    AlterConstraintAmbiguous(String),
    /// Invalid ALTER TABLE constraint operation.
    AlterConstraintNotFound(String),
    /// An explicit foreign-key column list must use PERIOD on both sides.
    ForeignKeyPeriodMismatch,
    /// A PERIOD foreign key supports only the NO ACTION referential action.
    ForeignKeyTemporalAction,

    /// extension not found
    ExtensionNotFound(String),

    /// can not to guess nullablity
    NullabilityUnknown(String),

    /// Argument type mismatch
    ArgumentTypeMismatch(FullName, usize),

    /// An access-method name already exists in the database catalog.
    DuplicateAccessMethod(String),
    /// An invalid PostgreSQL tablespace declaration or alteration.
    Tablespace(TablespaceProblem),
    /// Invalid PostgreSQL operator family or class declaration.
    InvalidOperatorFamilyDeclaration(String),

    /// duplicate def elem key
    DuplicateDefElemKey(DefElemKey),

    /// explicit cast not defined
    ExplicitCastNotDefined(TypeReference, TypeReference),

    /// A COALESCE argument follows a proven non-null operand.
    UnreachableCoalesceArgument(SemScalarExpr, SemScalarExpr),

    /// Coalesce expr type unknown
    CoalesceExprTypeUnknown(ExpressionList),

    /// Expression type not known
    ExpressionTypeNotKnown(SemScalarExpr),

    /// Operator Not Defined
    UndefinedOperator(
        AExprKind,
        OperatorName,
        OptionalExpression,
        OptionalExpression,
    ),

    /// Array Required
    RequireArray(SemScalarExpr, TypeReference),

    /// sub query not have a derived column
    SubQueryNotHaveColumnForDerivedColumnName,

    /// incompatible case values
    IncompatibleCaseValues(TypeList),

    /// case when expr type unknown
    CaseWhenExprTypeUnknown(SemScalarExpr),

    /// array type mismatch
    ArrayIndexTypeMismatch(SemScalarExpr, TypeReference),

    /// member access requires composite type
    MemberAccessRequiresCompositeType(FullName, String),

    /// function argument implicit cast not found
    FunctionArgImplicitCastNotFound(FullName, usize, TypeDefinition, SemScalarExpr),

    /// implicit cast not found
    ImplicitCastNotFound(TypeReference, TypeReference),

    /// no compatible table-function overload
    ParameterTypeMismatchForTableFunction(FullName, ArgumentBindingCollection),
}

impl AnalysisProblem {
    /// Report an operator declaration or change that cannot be applied.
    #[must_use]
    pub const fn invalid_operator_declaration(message: String, span: Option<StringSpan>) -> Self {
        Self::InvalidOperatorDeclaration(message, span)
    }

    /// Report an operator family declaration or change that cannot be applied.
    #[must_use]
    pub const fn invalid_operator_family_declaration(message: String) -> Self {
        Self::InvalidOperatorFamilyDeclaration(message)
    }

    /// Report a dependency that blocks procedure removal.
    #[must_use]
    pub const fn drop_procedure_dependency() -> Self {
        Self::DropProcedureDependency
    }

    /// Report conflicting or redundant procedure security clauses.
    #[must_use]
    pub const fn alter_procedure_duplicate_attribute() -> Self {
        Self::AlterProcedureDuplicateAttribute
    }

    /// Report a completed replica-identity validation failure.
    #[must_use]
    pub fn replica_identity(name: impl Into<FullName>, problem: ReplicaIdentityProblem) -> Self {
        Self::ReplicaIdentity(name.into(), problem)
    }

    /// Report a row-security action outside ALTER TABLE.
    #[must_use]
    pub const fn row_security_requires_table() -> Self {
        Self::RowSecurityRequiresTable
    }

    /// Wrap a structured project lint warning.
    #[must_use]
    pub fn lint(problem: &LintProblem) -> Self {
        Self::Lint(problem.clone())
    }

    /// Report an invalid `PostgreSQL` serial-family declaration.
    #[must_use]
    pub const fn serial(problem: SerialProblem) -> Self {
        Self::Serial(problem)
    }

    /// Report referenced columns without an eligible unique key.
    #[must_use]
    pub fn foreign_key_target_not_unique(table: impl Into<TableName>) -> Self {
        Self::ForeignKeyTargetNotUnique(table.into())
    }

    /// Report an FK with a matching but deferrable referenced key.
    #[must_use]
    pub fn foreign_key_target_not_immediate(table: impl Into<TableName>) -> Self {
        Self::ForeignKeyTargetNotImmediate(table.into())
    }

    /// Report an inline foreign key resolving to multiple referenced columns.
    #[must_use]
    pub fn inline_foreign_key_target_arity(table: impl Into<TableName>) -> Self {
        Self::InlineForeignKeyTargetArity(table.into())
    }

    /// Warn when PostgreSQL instances may choose different supporting indexes.
    #[must_use]
    pub fn foreign_key_supporting_index_ambiguous(table: impl Into<TableName>) -> Self {
        Self::ForeignKeySupportingIndexAmbiguous(table.into())
    }

    /// Report an omitted foreign-key column list without a referenced primary key.
    #[must_use]
    pub fn foreign_key_referenced_primary_key_missing(table: impl Into<TableName>) -> Self {
        Self::ForeignKeyReferencedPrimaryKeyMissing(table.into())
    }

    /// Report syntax unavailable on the explicitly selected engine version.
    #[must_use]
    pub fn incompatible_engine_version(
        feature: &str,
        required: u32,
        selected: Option<&str>,
    ) -> Self {
        Self::IncompatibleEngineVersion(EngineVersionProblem::new(feature, required, selected))
    }

    /// Invalid table-function output declaration.
    #[must_use]
    pub const fn table_function(problem: TableFunctionProblem) -> Self {
        Self::TableFunction(problem)
    }
    /// Retained table-function diagnostic identity.
    #[must_use]
    pub const fn table_function_problem(&self) -> Option<&TableFunctionProblem> {
        if let Self::TableFunction(problem) = self {
            Some(problem)
        } else {
            None
        }
    }
    /// Diagnostic index.
    #[must_use]
    pub fn index(problem: &IndexProblem) -> Self {
        Self::Index(problem.clone())
    }
    /// Structured index diagnostic independent of rendered text.
    #[must_use]
    pub const fn index_problem(&self) -> Option<&IndexProblem> {
        if let Self::Index(problem) = self {
            Some(problem)
        } else {
            None
        }
    }
    /// Diagnostic severity, independent of rendering and catalog applicability.
    #[must_use]
    pub const fn severity(&self) -> DiagnosticSeverity {
        match self {
            Self::AlterColumn(problem) => problem.reason().severity(),
            Self::Index(problem) => problem.severity(),
            Self::Lint(_)
            | Self::PrimaryKeyOverridesNull(..)
            | Self::UnreachableCoalesceArgument(..)
            | Self::IgnoredDomainCast(..)
            | Self::UnverifiedBinaryCastCompatibility(_)
            | Self::OpaqueDoBody(_)
            | Self::ForeignKeySupportingIndexAmbiguous(_) => DiagnosticSeverity::Warning,
            _ => DiagnosticSeverity::Error,
        }
    }

    /// Diagnostic alter column.
    #[must_use]
    pub fn alter_column(
        table: impl Into<TableName>,
        column: impl Into<ColumnName>,
        problem: &AlterColumnProblem,
    ) -> Self {
        Self::AlterColumn(ColumnAttributeProblem::new(table, column, problem))
    }
    /// Structured ALTER COLUMN validation outcome.
    #[must_use]
    pub const fn alter_column_problem(&self) -> Option<&ColumnAttributeProblem> {
        if let Self::AlterColumn(problem) = self {
            Some(problem)
        } else {
            None
        }
    }

    /// Report an absent ANALYZE target.
    #[must_use]
    pub fn sqlite_analyze_target_missing(name: impl Into<FullName>) -> Self {
        Self::SqliteAnalyzeTargetMissing(name.into())
    }

    /// Report an absent SQLite maintenance database.
    #[must_use]
    pub fn sqlite_maintenance_database_missing(name: &str) -> Self {
        Self::SqliteMaintenanceDatabaseMissing(name.to_owned())
    }

    /// Report a non-text VACUUM INTO destination.
    #[must_use]
    pub const fn sqlite_vacuum_destination_not_text() -> Self {
        Self::SqliteVacuumDestinationNotText
    }

    /// Diagnostic creation.
    #[must_use]
    pub const fn creation(problem: CreationProblem) -> Self {
        Self::Creation(problem)
    }
    /// Structured creation failure, independently of rendered diagnostic text.
    #[must_use]
    pub const fn creation_problem(&self) -> Option<&CreationProblem> {
        if let Self::Creation(problem) = self {
            Some(problem)
        } else {
            None
        }
    }

    /// Diagnostic rule.
    #[must_use]
    pub fn rule(problem: &RuleProblem) -> Self {
        Self::Rule(problem.clone())
    }
    /// Report an invalid PostgreSQL foreign-data wrapper declaration.
    #[must_use]
    pub fn foreign_data_wrapper(problem: &ForeignDataWrapperProblem) -> Self {
        Self::ForeignDataWrapper(problem.clone())
    }

    /// Report an invalid user mapping operation.
    #[must_use]
    pub fn invalid_user_mapping(problem: &UserMappingProblem) -> Self {
        Self::InvalidUserMapping(problem.clone())
    }

    /// Report an invalid PostgreSQL foreign server declaration.
    #[must_use]
    pub fn invalid_foreign_server(problem: &ForeignServerProblem) -> Self {
        Self::InvalidForeignServer(problem.clone())
    }

    /// Diagnostic ownership target.
    #[must_use]
    pub fn ownership_target(target: impl Into<OwnershipLookup>) -> Self {
        Self::Ownership(OwnershipProblem::target(target))
    }
    /// Diagnostic ownership role not found.
    #[must_use]
    pub fn ownership_role_not_found(name: &str) -> Self {
        Self::Ownership(OwnershipProblem::missing_role(name))
    }
    /// Ownership failure, independent of diagnostic formatting.
    #[must_use]
    pub const fn ownership_problem(&self) -> Option<&OwnershipProblem> {
        if let Self::Ownership(problem) = self {
            Some(problem)
        } else {
            None
        }
    }

    /// Diagnostic trigger.
    #[must_use]
    pub fn trigger(problem: &TriggerProblem) -> Self {
        Self::Trigger(problem.clone())
    }

    /// Diagnostic delete.
    #[must_use]
    pub const fn delete(kind: DeleteProblemKind) -> Self {
        Self::Delete(DeleteProblem::new(kind))
    }
    /// Structured DELETE violation, independently of diagnostic wording.
    #[must_use]
    pub const fn delete_problem(&self) -> Option<&DeleteProblem> {
        match self {
            Self::Delete(problem) => Some(problem),
            _ => None,
        }
    }

    /// Diagnostic view.
    #[must_use]
    pub fn view(problem: &ViewProblem) -> Self {
        Self::View(problem.clone())
    }

    /// Structured CREATE RULE failure, when this diagnostic describes a rule.
    #[must_use]
    pub const fn rule_problem(&self) -> Option<&RuleProblem> {
        if let Self::Rule(problem) = self {
            Some(problem)
        } else {
            None
        }
    }
    /// Structured view declaration or capability violation.
    #[must_use]
    pub const fn view_problem(&self) -> Option<&ViewProblem> {
        if let Self::View(problem) = self {
            Some(problem)
        } else {
            None
        }
    }
    /// Diagnostic update.
    #[must_use]
    pub fn update(kind: UpdateProblemKind, message: &str) -> Self {
        Self::Update(UpdateProblem::new(kind, message))
    }
    /// Structured UPDATE violation.
    #[must_use]
    pub const fn update_problem(&self) -> Option<&UpdateProblem> {
        match self {
            Self::Update(problem) => Some(problem),
            _ => None,
        }
    }
    /// Diagnostic insert.
    #[must_use]
    pub fn insert(kind: InsertProblemKind, message: &str) -> Self {
        Self::Insert(InsertProblem::new(kind, message))
    }

    /// Structured INSERT violation, independently of diagnostic wording.
    #[must_use]
    pub const fn insert_problem(&self) -> Option<&InsertProblem> {
        if let Self::Insert(problem) = self {
            Some(problem)
        } else {
            None
        }
    }

    /// A CALL target failure at its statement-relative location.
    #[must_use]
    pub const fn procedure_call(failure: ProcedureCallFailure, span: Option<StringSpan>) -> Self {
        Self::ProcedureCall(failure, span)
    }

    /// Report a signature-independent invocation violation.
    #[must_use]
    pub const fn call_argument(problem: CallArgumentProblem) -> Self {
        Self::CallArgument(problem)
    }

    /// Report a structured SELECT clause violation without inventing a source location.
    #[must_use]
    pub const fn query(problem: QueryProblem) -> Self {
        Self::Query(problem)
    }
    /// Structured SELECT violation, independently of its diagnostic rendering.
    #[must_use]
    pub const fn query_problem(&self) -> Option<&QueryProblem> {
        match self {
            Self::Query(problem) => Some(problem),
            _ => None,
        }
    }
    /// Invalid membership predicate.
    #[must_use]
    pub const fn membership(problem: MembershipProblem) -> Self {
        Self::Membership(problem)
    }

    /// Construct a distinctness diagnostic.
    #[must_use]
    pub const fn distinct(problem: DistinctProblem) -> Self {
        Self::Distinct(problem)
    }

    /// Report a TABLESAMPLE semantic problem.
    #[must_use]
    pub const fn table_sample(problem: TableSampleProblem) -> Self {
        Self::TableSample(problem)
    }

    /// Report an explicit collation binding or applicability failure.
    #[must_use]
    pub const fn collate(problem: CollateProblem) -> Self {
        Self::Collate(problem)
    }

    /// A truth-test operand typing or literal-conversion failure.
    #[must_use]
    pub const fn truth_test(problem: TruthTestProblem) -> Self {
        Self::TruthTest(problem)
    }

    /// A constant PostgreSQL OID alias input is syntactically invalid.
    #[must_use]
    pub fn invalid_oid_alias_literal(target: String, literal: &str) -> Self {
        Self::InvalidOidAliasLiteral(OidAliasLiteralProblem {
            target,
            literal: literal.to_owned(),
        })
    }

    /// An ARRAY constructor typing failure.
    #[must_use]
    pub const fn array(problem: ArrayProblem) -> Self {
        Self::Array(problem)
    }

    /// Report a `PostgreSQL` GREATEST/LEAST semantic failure.
    #[must_use]
    pub const fn min_max(problem: MinMaxProblem) -> Self {
        Self::MinMax(problem)
    }
    /// Report conflicting or invalid SQL-derived parameter requirements.
    #[must_use]
    pub fn parameter_constraint(message: &str) -> Self {
        Self::ParameterConstraint(ParameterConstraintProblem::new(message))
    }

    /// Report an unsupported, unbounded inference search without rejecting SQL.
    #[must_use]
    pub fn inference_candidate_space_unsupported(operation: &str) -> Self {
        Self::InferenceCandidateSpaceUnsupported(InferenceCandidateSpaceProblem {
            operation: operation.to_owned(),
        })
    }

    /// Stable diagnostic classification, independent of formatted debug output.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive dispatch for diagnostic variants"
    )]
    pub fn code(&self) -> &str {
        match self {
            Self::RowSecurityRequiresTable => "row_security_requires_table",
            Self::ReplicaIdentity(..) => "replica_identity_invalid",
            Self::Lint(problem) => problem.code(),
            Self::IncompatibleEngineVersion(_) => "incompatible_engine_version",
            Self::ParameterTypeUnresolved(_) => "parameter_type_unresolved",
            Self::InferenceCandidateSpaceUnsupported(_) => "inference_candidate_space_unsupported",
            Self::OperatorNameSyntax(_) => "operator_name_syntax",
            Self::CrossDatabaseOperatorReference(_) => "cross_database_operator_reference",
            Self::QueryAnalysis(problem) => problem.code(),
            Self::SqliteReindexTargetMissing(_) => "sqlite_reindex_target_missing",
            Self::TursoOptimizeIndexMissing(_) => "turso_optimize_index_missing",
            Self::TursoOptimizeIndexRequired => "turso_optimize_index_required",
            Self::SqliteAnalyzeTargetMissing(_) => "sqlite_analyze_target_missing",
            Self::SqliteMaintenanceDatabaseMissing(_) => "sqlite_maintenance_database_missing",
            Self::SqliteVacuumDestinationNotText => "sqlite_vacuum_destination_not_text",
            Self::Index(problem) => problem.code(),
            Self::AlterColumn(problem) => problem.code(),
            Self::Serial(problem) => problem.code(),
            Self::Sequence(problem) => problem.code(),
            Self::Creation(_) => "conflicting_creation",
            Self::AlterProcedureDuplicateAttribute => "alter_procedure_duplicate_attribute",
            Self::AlterFunctionDuplicateAttribute => "alter_function_duplicate_attribute",
            Self::DropType(problem) => problem.code(),
            Self::DropTable(problem) => problem.code(),
            Self::DropExtension(problem) => problem.code(),
            Self::DropForeignDataWrapper(problem) => problem.code(),
            Self::DropConversion(problem) => problem.code(),
            Self::DropIndex(problem) => problem.code(),
            Self::DropSchema(problem) => problem.code(),
            Self::DropFunctionDependency(_) => "drop_function_dependency",
            Self::DropProcedureDependency => "drop_procedure_dependency",
            Self::Ownership(problem) => problem.code(),
            Self::Privilege(_) => "invalid_privilege_declaration",
            Self::Rule(_) => "rule_invalid_definition",
            Self::ForeignDataWrapper(_) => "foreign_data_wrapper_invalid_definition",
            Self::InvalidForeignServer(_) => "invalid_foreign_server",
            Self::InvalidUserMapping(_) => "invalid_user_mapping",
            Self::InvalidFunctionSignature(_) => "invalid_function_signature",
            Self::InvalidConversionDeclaration(..) => "invalid_conversion_declaration",
            Self::InvalidTextSearchTemplate(..) => "invalid_text_search_template",
            Self::InvalidTextSearchParser(..) => "invalid_text_search_parser",
            Self::InvalidTextSearchConfiguration(..) => "invalid_text_search_configuration",
            Self::InvalidTextSearchDictionary(..) => "invalid_text_search_dictionary",
            Self::InvalidOperatorDeclaration(..) => "invalid_operator_declaration",
            Self::InvalidCastDeclaration(..) => "invalid_cast_declaration",
            Self::UnverifiedBinaryCastCompatibility(_) => "unverified_binary_cast_compatibility",
            Self::InvalidLanguageDeclaration(..) => "invalid_language_declaration",
            Self::IgnoredDomainCast(..) => "ignored_domain_cast",
            Self::ProcedureCall(..) => "procedure_call_failed",
            Self::OpaqueDoBody(_) => "opaque_do_body",
            Self::InvalidBaseType(_) => "base_type_invalid_definition",
            Self::Trigger(_) => "trigger_invalid_definition",
            Self::View(problem) => problem.code(),
            Self::Insert(_) => "insert_semantics",
            Self::Update(_) => "update_semantics",
            Self::Delete(_) => "delete_semantics",
            Self::Query(problem) => problem.code(),
            Self::TableFunction(problem) => problem.code(),
            Self::CallArgument(problem) => problem.code(),
            Self::MinMax(problem) => problem.code(),
            Self::Array(problem) => problem.code(),
            Self::InvalidOidAliasLiteral(_) => "invalid_oid_alias_literal",
            Self::TruthTest(problem) => problem.code(),
            Self::ColumnNullabilityConflict(..) => "column_nullability_conflict",
            Self::PrimaryKeyOverridesNull(..) => "primary_key_overrides_null",
            Self::Check(problem) => problem.code(),
            Self::Collate(problem) => problem.code(),
            Self::TableSample(problem) => problem.code(),
            Self::Distinct(problem) => problem.code(),
            Self::Membership(problem) => problem.code(),
            Self::ParameterConstraint(_) => "parameter_constraint",
            Self::NameResolution(problem) => problem.code(),
            Self::OverloadResolution(problem) => problem.code(),
            Self::ForeignKeyReferencedPrimaryKeyMissing(_) => {
                "foreign_key_referenced_primary_key_missing"
            }
            Self::ForeignKeyTargetNotUnique(_) => "foreign_key_target_not_unique",
            Self::ForeignKeyTargetNotImmediate(_) => "foreign_key_target_not_immediate",
            Self::InlineForeignKeyTargetArity(_) => "inline_foreign_key_target_arity",
            Self::ForeignKeyTemporalKeyMissing(_) => "foreign_key_temporal_key_missing",
            Self::ForeignKeySupportingIndexAmbiguous(_) => "foreign_key_supporting_index_ambiguous",
            Self::TemporalPeriodType(_) => "temporal_period_type",
            Self::TemporalKeyTooShort => "temporal_key_too_short",
            Self::AlterConstraintInvalid(..) => "alter_constraint_invalid",
            Self::AlterConstraintAmbiguous(_) => "alter_constraint_ambiguous",
            Self::AlterConstraintNotFound(_) => "alter_constraint_not_found",
            Self::ForeignKeyPeriodMismatch => "foreign_key_period_mismatch",
            Self::ForeignKeyTemporalAction => "foreign_key_temporal_action",
            Self::ExtensionNotFound(..) => "extension_not_found",
            Self::NullabilityUnknown(..) => "nullability_unknown",
            Self::ArgumentTypeMismatch(..) => "argument_type_mismatch",
            Self::InvalidOperatorFamilyDeclaration(_) => "invalid_operator_family_declaration",
            Self::DuplicateAccessMethod(_) => "duplicate_access_method",
            Self::Tablespace(_) => "tablespace",
            Self::DuplicateDefElemKey(..) => "duplicate_def_elem_key",
            Self::ExplicitCastNotDefined(..) => "explicit_cast_not_defined",
            Self::CoalesceExprTypeUnknown(..) => "coalesce_expr_type_unknown",
            Self::UnreachableCoalesceArgument(..) => "unreachable_coalesce_argument",
            Self::ExpressionTypeNotKnown(..) => "expression_type_not_known",
            Self::UndefinedOperator(..) => "undefined_operator",
            Self::RequireArray(..) => "require_array",
            Self::SubQueryNotHaveColumnForDerivedColumnName => {
                "sub_query_not_have_column_for_derived_column_name"
            }
            Self::IncompatibleCaseValues(..) => "incompatible_case_values",
            Self::CaseWhenExprTypeUnknown(..) => "case_when_expr_type_unknown",
            Self::ArrayIndexTypeMismatch(..) => "array_index_type_mismatch",
            Self::MemberAccessRequiresCompositeType(..) => "member_access_requires_composite_type",
            Self::FunctionArgImplicitCastNotFound(..) => "function_arg_implicit_cast_not_found",
            Self::ImplicitCastNotFound(..) => "implicit_cast_not_found",
            Self::ParameterTypeMismatchForTableFunction(..) => {
                "parameter_type_mismatch_for_table_function"
            }
        }
    }

    /// Retained statement-relative byte range, when recorded during analysis.
    #[must_use]
    pub fn statement_relative_span(&self) -> Option<StringSpan> {
        match self {
            Self::Lint(problem) => problem.span(),
            Self::InvalidConversionDeclaration(_, span)
            | Self::InvalidTextSearchTemplate(_, span)
            | Self::InvalidTextSearchParser(_, span)
            | Self::InvalidTextSearchConfiguration(_, span)
            | Self::InvalidTextSearchDictionary(_, span)
            | Self::InvalidOperatorDeclaration(_, span)
            | Self::InvalidLanguageDeclaration(_, span)
            | Self::InvalidCastDeclaration(_, span)
            | Self::UnverifiedBinaryCastCompatibility(span)
            | Self::IgnoredDomainCast(_, span)
            | Self::ProcedureCall(_, span)
            | Self::OpaqueDoBody(span) => *span,
            Self::NameResolution(problem) => problem.statement_relative_span(),
            Self::CallArgument(problem) => problem.statement_relative_span(),
            Self::InvalidBaseType(problem) => problem.span,
            _ => None,
        }
    }

    /// Presentation data for implemented diagnostics. Unimplemented renderers remain absent.
    #[must_use]
    pub fn render_metadata(&self) -> Option<DiagnosticMetadata> {
        Some(match self {
            Self::Lint(problem) => problem.render_metadata(),
            Self::ColumnNullabilityConflict(..)
            | Self::PrimaryKeyOverridesNull(..)
            | Self::RowSecurityRequiresTable
            | Self::ReplicaIdentity(..)
            | Self::IncompatibleEngineVersion(_)
            | Self::Sequence(_)
            | Self::ForeignKeyReferencedPrimaryKeyMissing(_)
            | Self::InlineForeignKeyTargetArity(_)
            | Self::ForeignKeyTargetNotImmediate(_)
            | Self::ForeignKeyTargetNotUnique(_)
            | Self::ForeignKeyTemporalKeyMissing(_)
            | Self::ForeignKeySupportingIndexAmbiguous(_)
            | Self::TemporalPeriodType(_)
            | Self::TemporalKeyTooShort
            | Self::AlterConstraintInvalid(..)
            | Self::AlterConstraintAmbiguous(_)
            | Self::AlterConstraintNotFound(_)
            | Self::ForeignKeyPeriodMismatch
            | Self::ForeignKeyTemporalAction
            | Self::ParameterTypeUnresolved(_)
            | Self::InferenceCandidateSpaceUnsupported(_)
            | Self::CoalesceExprTypeUnknown(..)
            | Self::OperatorNameSyntax(_)
            | Self::AlterFunctionDuplicateAttribute
            | Self::AlterProcedureDuplicateAttribute
            | Self::DropType(_)
            | Self::DropTable(_)
            | Self::DropExtension(_)
            | Self::DropForeignDataWrapper(_)
            | Self::DropConversion(_)
            | Self::DropIndex(_)
            | Self::DropSchema(_)
            | Self::DropProcedureDependency
            | Self::DropFunctionDependency(_)
            | Self::ForeignDataWrapper(_)
            | Self::InvalidForeignServer(_)
            | Self::InvalidUserMapping(_)
            | Self::InvalidFunctionSignature(_)
            | Self::InvalidConversionDeclaration(..)
            | Self::InvalidTextSearchTemplate(..)
            | Self::InvalidTextSearchParser(..)
            | Self::InvalidTextSearchConfiguration(..)
            | Self::InvalidTextSearchDictionary(..)
            | Self::InvalidOperatorDeclaration(..)
            | Self::InvalidLanguageDeclaration(..)
            | Self::InvalidCastDeclaration(..)
            | Self::SqliteReindexTargetMissing(_)
            | Self::TursoOptimizeIndexMissing(_)
            | Self::TursoOptimizeIndexRequired
            | Self::SqliteAnalyzeTargetMissing(_)
            | Self::SqliteMaintenanceDatabaseMissing(_)
            | Self::SqliteVacuumDestinationNotText
            | Self::IgnoredDomainCast(..)
            | Self::UnverifiedBinaryCastCompatibility(_)
            | Self::InvalidBaseType(_)
            | Self::CrossDatabaseOperatorReference(_) => {
                DiagnosticMetadata::from(self.diagnostic_message())
            }
            Self::ProcedureCall(_, span) | Self::OpaqueDoBody(span) => {
                let mut metadata = DiagnosticMetadata::from(self.diagnostic_message());
                if let Some(span) = span {
                    metadata = metadata.with_label("opaque DO statement", *span);
                }
                metadata
            }
            Self::QueryAnalysis(problem) => DiagnosticMetadata::from(problem.message()),
            Self::Index(problem) => problem.render_metadata(),
            Self::UnreachableCoalesceArgument(..) => DiagnosticMetadata::from(
                "COALESCE argument is unreachable after a non-null operand",
            ),
            Self::AlterColumn(problem) => problem.render_metadata(),
            Self::Serial(problem) => problem.render_metadata(),
            Self::Creation(problem) => problem.render_metadata(),
            Self::Ownership(problem) => problem.render_metadata(),
            Self::Privilege(problem) => DiagnosticMetadata::from(problem.diagnostic_message()),
            Self::Rule(problem) => problem.render_metadata(),
            Self::Trigger(problem) => problem.render_metadata(),
            Self::View(problem) => problem.render_metadata(),
            Self::Insert(problem) => problem.render_metadata(),
            Self::Update(problem) => problem.render_metadata(),
            Self::Delete(problem) => problem.render_metadata(),
            Self::Query(problem) => problem.render_metadata(),
            Self::TableFunction(problem) => problem.render_metadata(),
            Self::CallArgument(problem) => problem.render_metadata(),
            Self::MinMax(problem) => problem.render_metadata(),
            Self::Array(problem) => problem.render_metadata(),
            Self::TruthTest(problem) => problem.render_metadata(),
            Self::Check(problem) => problem.render_metadata(),
            Self::Collate(problem) => problem.render_metadata(),
            Self::TableSample(problem) => problem.render_metadata(),
            Self::Distinct(problem) => problem.render_metadata(),
            Self::Membership(problem) => problem.render_metadata(),
            Self::ParameterConstraint(problem) => problem.render_metadata(),
            Self::NameResolution(problem) => return problem.render_metadata(),
            _ => return None,
        })
    }
}

/// Diagnostic facts for a rejected PostgreSQL base type declaration or settings change.
#[derive(Clone, Debug, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct BaseTypeProblem {
    /// Qualified name of the declaration.
    name: FullName,
    /// Reason the declaration cannot be applied.
    reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    altering: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    span: Option<StringSpan>,
}

impl DiagnosticMessage for BaseTypeProblem {
    fn diagnostic_message(&self) -> String {
        let action = if self.altering == Some(true) {
            "alter"
        } else {
            "define"
        };
        format!("cannot {action} base type {}: {}", self.name, self.reason)
    }
}

impl AnalysisProblem {
    /// Report a base type declaration that cannot be applied.
    #[must_use]
    pub fn invalid_base_type(name: &FullName, reason: &str) -> Self {
        Self::InvalidBaseType(BaseTypeProblem {
            name: name.clone(),
            reason: reason.to_owned(),
            altering: None,
            span: None,
        })
    }

    /// Report a base type settings change that cannot be applied.
    #[must_use]
    pub fn invalid_base_type_settings(
        name: &FullName,
        reason: &str,
        span: Option<StringSpan>,
    ) -> Self {
        Self::InvalidBaseType(BaseTypeProblem {
            name: name.clone(),
            reason: reason.to_owned(),
            altering: Some(true),
            span,
        })
    }
}

/// The function and reason a declaration cannot be applied.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct FunctionSignatureProblem {
    name: FullName,
    reason: String,
}

impl DiagnosticMessage for FunctionSignatureProblem {
    fn diagnostic_message(&self) -> String {
        format!("cannot declare function {}: {}", self.name, self.reason)
    }
}

impl AnalysisProblem {
    /// Report a function declaration with a signature that cannot be registered.
    #[must_use]
    pub fn invalid_function_signature(name: impl Into<FullName>, reason: String) -> Self {
        Self::InvalidFunctionSignature(FunctionSignatureProblem {
            name: name.into(),
            reason,
        })
    }
}

fn coalesce_type_message(expressions: &ExpressionList) -> String {
    format!("COALESCE operands do not have a common implicit result type: {expressions}")
}

impl DiagnosticMessage for AnalysisProblem {
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive dispatch for diagnostic variants"
    )]
    fn diagnostic_message(&self) -> String {
        match self {
            Self::RowSecurityRequiresTable => "row-security actions require ALTER TABLE".to_owned(),
            Self::ReplicaIdentity(name, reason) => {
                format!("invalid replica identity for {name}: {}", reason.message())
            }
            Self::Lint(problem) => problem.diagnostic_message(),
            Self::IncompatibleEngineVersion(problem) => problem.diagnostic_message(),
            Self::InferenceCandidateSpaceUnsupported(problem) => format!(
                "type inference for {} would require a catalog-wide candidate search; this inference strategy is unsupported, not evidence of invalid SQL; provide SQL type context or an explicit input type hint",
                problem.operation
            ),
            Self::ParameterTypeUnresolved(problem) => problem.message(),
            Self::OperatorNameSyntax(parts) => Self::operator_name_syntax_message(parts),
            Self::CrossDatabaseOperatorReference(parts) => format!(
                "cross-database operator references are not supported: {}",
                parts.join(".")
            ),
            Self::QueryAnalysis(problem) => problem.diagnostic_message(),
            Self::SqliteReindexTargetMissing(name) => format!("REINDEX target {name} does not exist"),
            Self::TursoOptimizeIndexMissing(name) => format!("OPTIMIZE INDEX target {name} does not exist"),
            Self::TursoOptimizeIndexRequired => "OPTIMIZE INDEX requires Turso".to_owned(),
            Self::SqliteAnalyzeTargetMissing(name) => format!("ANALYZE target {name} does not exist"),
            Self::SqliteMaintenanceDatabaseMissing(name) => format!("unknown SQLite database {name}"),
            Self::SqliteVacuumDestinationNotText => "VACUUM INTO requires a text filename".to_owned(),
            Self::Array(problem) => problem.diagnostic_message(),
            Self::InvalidOidAliasLiteral(problem) => format!(
                "invalid input for PostgreSQL type {}: {:?}",
                problem.target, problem.literal
            ),
            Self::TruthTest(problem) => problem.diagnostic_message(),
            Self::Check(problem) => problem.diagnostic_message(),
            Self::Collate(problem) => problem.diagnostic_message(),
            Self::TableSample(problem) => problem.diagnostic_message(),
            Self::Distinct(problem) => problem.diagnostic_message(),
            Self::Membership(problem) => problem.diagnostic_message(),
            Self::Index(problem) => problem.diagnostic_message(),
            Self::AlterColumn(problem) => problem.diagnostic_message(),
            Self::MinMax(problem) => problem.diagnostic_message(),
            Self::CallArgument(problem) => problem.diagnostic_message(),
            Self::Serial(problem) => problem.diagnostic_message(),
            Self::Creation(problem) => problem.diagnostic_message(),
            Self::AlterProcedureDuplicateAttribute => {
                "conflicting or redundant ALTER PROCEDURE security attributes".to_owned()
            }
            Self::AlterFunctionDuplicateAttribute => {
                "conflicting or redundant ALTER FUNCTION attributes".to_owned()
            }
            Self::DropType(problem) => problem.diagnostic_message(),
            Self::DropTable(problem) => problem.diagnostic_message(),
            Self::DropExtension(problem) => problem.diagnostic_message(),
            Self::DropForeignDataWrapper(problem) => problem.diagnostic_message(),
            Self::DropConversion(problem) => problem.diagnostic_message(),
            Self::DropIndex(problem) => problem.diagnostic_message(),
            Self::DropSchema(problem) => problem.diagnostic_message(),
            Self::DropProcedureDependency => "cannot drop procedure because other objects depend on it".to_owned(),
            Self::DropFunctionDependency(dependent) => {
                format!("cannot drop function because {dependent} depends on it")
            }
            Self::Rule(problem) => problem.diagnostic_message(),
            Self::ForeignDataWrapper(problem) => problem.diagnostic_message(),
            Self::InvalidFunctionSignature(problem) => problem.diagnostic_message(),
            Self::InvalidForeignServer(problem) => problem.diagnostic_message(),
Self::InvalidUserMapping(problem) => problem.diagnostic_message(),
            Self::ColumnNullabilityConflict(table, column) => format!("conflicting NULL/NOT NULL declarations for column {column} of table {table}"),
            Self::PrimaryKeyOverridesNull(table, column) => format!("PRIMARY KEY overrides explicit NULL for column {column} of table {table}; the column is NOT NULL"),
            Self::InvalidConversionDeclaration(problem, _) => problem.to_string(),
            Self::InvalidTextSearchTemplate(message, _)
            | Self::InvalidTextSearchParser(message, _)
            | Self::InvalidTextSearchConfiguration(message, _)
            | Self::InvalidTextSearchDictionary(message, _)
            | Self::InvalidOperatorDeclaration(message, _)
            | Self::InvalidLanguageDeclaration(message, _)
            | Self::InvalidCastDeclaration(message, _)
            | Self::IgnoredDomainCast(message, _)
            | Self::InvalidOperatorFamilyDeclaration(message) => message.clone(),
            Self::Tablespace(problem) => problem.to_string(),
            Self::UnverifiedBinaryCastCompatibility(_) => "sql-fun has not verified ABI or binary representation compatibility for this cast. Successful analysis does not guarantee runtime compatibility.".to_owned(),
            Self::ProcedureCall(failure, _) => failure.message(),
            Self::OpaqueDoBody(_) => "The DO body is opaque. sql-fun does not analyze or execute it. Subsequent analysis does not reflect its catalog effects.".to_owned(),
            Self::InvalidBaseType(problem) => problem.diagnostic_message(),
            Self::Ownership(problem) => problem.diagnostic_message(),
            Self::Sequence(problem) => problem.diagnostic_message(),
            Self::Privilege(problem) => problem.diagnostic_message(),
            Self::Trigger(problem) => problem.diagnostic_message(),
            Self::View(problem) => problem.diagnostic_message(),
            Self::Insert(problem) => problem.diagnostic_message(),
            Self::Delete(problem) => problem.diagnostic_message(),
            Self::Update(problem) => problem.diagnostic_message(),
            Self::Query(problem) => problem.diagnostic_message(),
            Self::TableFunction(problem) => problem.diagnostic_message(),
            Self::ParameterConstraint(problem) => problem.diagnostic_message(),
            Self::NameResolution(problem) => problem.diagnostic_message(),
            Self::OverloadResolution(problem) => problem.diagnostic_message(),
            Self::ForeignKeyReferencedPrimaryKeyMissing(_)
            | Self::InlineForeignKeyTargetArity(_)
            | Self::ForeignKeyTargetNotImmediate(_)
            | Self::ForeignKeyTargetNotUnique(_)
            | Self::ForeignKeyTemporalKeyMissing(_)
            | Self::ForeignKeySupportingIndexAmbiguous(_)
            | Self::TemporalPeriodType(_)
            | Self::TemporalKeyTooShort
            | Self::AlterConstraintInvalid(..)
            | Self::AlterConstraintAmbiguous(_)
            | Self::AlterConstraintNotFound(_)
            | Self::ForeignKeyPeriodMismatch
            | Self::ForeignKeyTemporalAction
            | Self::ArgumentTypeMismatch(..)
            | Self::MemberAccessRequiresCompositeType(..)
            | Self::FunctionArgImplicitCastNotFound(..)
            | Self::ParameterTypeMismatchForTableFunction(..) => {
                fragments_text(&self.diagnostic_fragments())
            }
            Self::ExtensionNotFound(name) => format!("extension not found: {name}"),
            Self::NullabilityUnknown(name) => {
                format!("nullability could not be determined for {name}")
            }
            Self::DuplicateAccessMethod(name) => format!("access method {name:?} already exists"),
            Self::DuplicateDefElemKey(key) => format!("duplicate definition option: {key}"),
            Self::ExplicitCastNotDefined(source, target) => {
                format!("explicit cast from {source} to {target} is not defined")
            }
            Self::ExpressionTypeNotKnown(expression) => {
                format!("SQL type of {} could not be determined", expression.kind())
            }
            Self::UndefinedOperator(_, operator, left, right) => {
                undefined_operator_message(operator, left, right)
            }
            Self::RequireArray(_, ty) => {
                format!("array operation requires an array value, found {ty}")
            }
            Self::SubQueryNotHaveColumnForDerivedColumnName => {
                "subquery has no column for the derived column name".to_owned()
            }
            Self::IncompatibleCaseValues(types) => {
                format!("CASE result expressions have no common type: {types}")
            }
            Self::CaseWhenExprTypeUnknown(_) => {
                "SQL type of a CASE WHEN condition could not be determined".to_owned()
            }
            Self::ArrayIndexTypeMismatch(_, ty) => {
                format!("array subscript has an incompatible type: {ty}")
            }
            Self::ImplicitCastNotFound(source, target) => {
                format!("implicit cast from {source} to {target} is not defined")
            }
            Self::UnreachableCoalesceArgument(..) => {
                "COALESCE argument is unreachable after a non-null operand".to_owned()
            }
            Self::CoalesceExprTypeUnknown(expressions) => coalesce_type_message(expressions),
        }
    }

    fn diagnostic_fragments(&self) -> Vec<DiagnosticMessageFragment<'_>> {
        match self {
            Self::NameResolution(problem) => problem.diagnostic_fragments(),
            Self::OverloadResolution(problem) => problem.diagnostic_fragments(),
            Self::Index(problem) => problem.diagnostic_fragments(),
            Self::AlterColumn(problem) => problem.diagnostic_fragments(),
            Self::Creation(problem) => problem.diagnostic_fragments(),
            Self::View(problem) => problem.diagnostic_fragments(),
            Self::Rule(problem) => problem.diagnostic_fragments(),
            Self::Trigger(problem) => problem.diagnostic_fragments(),
            Self::Delete(problem) => problem.diagnostic_fragments(),
            Self::ForeignKeyReferencedPrimaryKeyMissing(table) => vec![
                "referenced table ".into(),
                table.into(),
                " has no primary key".into(),
            ],
            Self::ForeignKeyTargetNotUnique(table) => vec![
                "no unique key matches the foreign key's referenced columns on ".into(),
                table.into(),
            ],
            Self::ForeignKeyTargetNotImmediate(table) => vec![
                "foreign key requires a non-deferrable referenced key on ".into(),
                table.into(),
            ],
            Self::InlineForeignKeyTargetArity(table) => vec![
                "inline foreign key requires a single referenced column on ".into(),
                table.into(),
            ],
            Self::ForeignKeySupportingIndexAmbiguous(table) => vec![
                "more than one index can support the foreign key referencing ".into(),
                table.into(),
                ". PostgreSQL instances with different migration or index creation histories may choose different indexes, which can change RESTRICT and CASCADE outcomes".into(),
            ],
            Self::ForeignKeyTemporalKeyMissing(table) => vec![
                "referenced table ".into(),
                table.into(),
                " has no matching WITHOUT OVERLAPS key".into(),
            ],
            Self::TemporalKeyTooShort => {
                vec!["a WITHOUT OVERLAPS key requires at least two columns".into()]
            }
            Self::AlterConstraintNotFound(name) => {
                vec![format!("constraint {name} was not found").into()]
            }
            Self::AlterConstraintAmbiguous(name) => {
                vec![format!("constraint name {name} matches multiple declarations").into()]
            }
            Self::AlterConstraintInvalid(name, reason) => {
                vec![format!("cannot change constraint {name}: {}", reason.message()).into()]
            }
            Self::TemporalPeriodType(column) => vec![
                "temporal period column ".into(),
                column.into(),
                " must have a range or multirange type".into(),
            ],
            Self::ForeignKeyPeriodMismatch => {
                vec!["a temporal foreign key must specify PERIOD on the referencing and any explicit referenced column list".into()]
            }
            Self::ForeignKeyTemporalAction => vec![
                "a PERIOD foreign key supports only NO ACTION for ON UPDATE and ON DELETE".into(),
            ],
            Self::ArgumentTypeMismatch(name, index) => vec![
                format!("argument {index} has an incompatible type for ").into(),
                name.into(),
            ],
            Self::MemberAccessRequiresCompositeType(name, member) => vec![
                format!("member {member} of ").into(),
                name.into(),
                " requires a composite type".into(),
            ],
            Self::FunctionArgImplicitCastNotFound(name, index, ty, expression) => vec![
                format!("argument {index} of ").into(),
                name.into(),
                format!(" ({expression}) cannot be implicitly cast to {ty}").into(),
            ],
            Self::ParameterTypeMismatchForTableFunction(name, arguments) => vec![
                "no matching table-function signature for ".into(),
                name.into(),
                format!(" with {arguments}").into(),
            ],
            _ => vec![self.diagnostic_message().into()],
        }
    }
}

fn undefined_operator_message(
    operator: &OperatorName,
    left: &OptionalExpression,
    right: &OptionalExpression,
) -> String {
    match (left.expression(), right.expression()) {
        (Some(left), Some(right)) => {
            format!("operator {operator} has no definition for {left} and {right}")
        }
        (Some(operand), None) | (None, Some(operand)) => {
            format!("operator {operator} has no definition for {operand}")
        }
        (None, None) => {
            format!("operator {operator} has no definition for the supplied operands")
        }
    }
}

#[cfg(test)]
mod diagnostic_message_tests {
    use crate::analysis_problem::SemScalarExpr;

    use crate::analysis_problem::{
        AExprKind, AnalysisProblem, DiagnosticMessage, RuleProblem, TriggerProblem,
    };

    #[test]
    fn unresolved_binding_messages_agree_and_remain_errors() {
        let problem = AnalysisProblem::parameter_type_unresolved(2);
        let expected = "application input binding for parameter $2 is unresolved; supply a supported explicit input type hint; an SQL result cast may be insufficient";
        assert_eq!(problem.code(), "parameter_type_unresolved");
        assert_eq!(problem.severity(), super::DiagnosticSeverity::Error);
        assert_eq!(problem.diagnostic_message(), expected);
        assert_eq!(problem.render_metadata().unwrap().message(), expected);
    }

    #[test]
    fn rule_and_trigger_messages_explain_the_problem_without_debug_output() {
        let rule = AnalysisProblem::rule(&RuleProblem::target("public.orders"));
        let trigger = AnalysisProblem::trigger(&TriggerProblem::function("public.audit"));

        assert_eq!(
            rule.diagnostic_message(),
            "rule target public.orders does not resolve to a supported relation"
        );
        assert_eq!(
            trigger.diagnostic_message(),
            "trigger function public.audit is missing or is not usable as a trigger function"
        );
    }

    #[test]
    fn undefined_operator_message_does_not_expose_rust_expression_debug_text() {
        let problem = AnalysisProblem::undefined_operator(
            AExprKind::new("operator"),
            "+",
            Some(SemScalarExpr::new("literal", None, Some(true))),
            None::<SemScalarExpr>,
        );

        assert_eq!(
            problem.diagnostic_message(),
            "operator + has no definition for literal of undetermined type"
        );
    }
}

impl AnalysisProblem {
    /// Report a missing type named in a drop statement.
    pub fn drop_type_missing(name: impl Into<FullName>) -> Self {
        Self::DropType(DropTypeProblem::Missing(name.into()))
    }

    /// Report a type ineligible for the written drop command.
    pub fn drop_type_wrong_kind(name: impl Into<FullName>) -> Self {
        Self::DropType(DropTypeProblem::WrongKind(name.into()))
    }

    /// Report a type drop that names another database.
    pub fn drop_type_cross_database(name: impl Into<FullName>) -> Self {
        Self::DropType(DropTypeProblem::CrossDatabase(name.into()))
    }

    /// Report a registered dependent that blocks a type drop.
    pub fn drop_type_dependency(name: impl Into<FullName>) -> Self {
        Self::DropType(DropTypeProblem::Dependency(name.into()))
    }

    /// Report a required cascading removal that type drop analysis cannot apply.
    pub fn drop_type_unsupported_cascade(name: impl Into<FullName>) -> Self {
        Self::DropType(DropTypeProblem::UnsupportedCascade(name.into()))
    }

    /// extension not found
    #[must_use]
    pub fn extension_not_found(name: &str) -> Self {
        Self::ExtensionNotFound(String::from(name))
    }

    /// expression nullability not known
    #[must_use]
    pub fn nullability_unknown(item_name: &str) -> Self {
        Self::NullabilityUnknown(String::from(item_name))
    }

    /// function argument type mismatch
    #[must_use]
    pub fn argument_type_mismatch(func_name: impl Into<FullName>, index: usize) -> Self {
        Self::ArgumentTypeMismatch(func_name.into(), index)
    }

    /// duplicate name in definition element
    #[must_use]
    pub fn duplicate_def_elem_key(key: impl Into<DefElemKey>) -> Self {
        Self::DuplicateDefElemKey(key.into())
    }

    /// doing explicit cast conversion , but not allowed
    #[must_use]
    pub fn explicit_cast_not_defined(
        source: impl Into<TypeReference>,
        target: impl Into<TypeReference>,
    ) -> Self {
        Self::ExplicitCastNotDefined(source.into(), target.into())
    }

    /// expression requires array but not
    #[must_use]
    pub fn array_required(
        expr: impl Into<SemScalarExpr>,
        type_inspected: impl Into<TypeReference>,
    ) -> Self {
        Self::RequireArray(expr.into(), type_inspected.into())
    }

    /// array index type not integer
    #[must_use]
    pub fn array_index_type_mismatch(
        expr: impl Into<SemScalarExpr>,
        type_inspected: impl Into<TypeReference>,
    ) -> Self {
        Self::ArrayIndexTypeMismatch(expr.into(), type_inspected.into())
    }

    /// member accessing to non-composite type
    #[must_use]
    pub fn member_access_requires_composite_type(
        type_name: impl Into<FullName>,
        member_name: &str,
    ) -> Self {
        Self::MemberAccessRequiresCompositeType(type_name.into(), member_name.to_string())
    }

    /// operator not defined
    #[track_caller]
    #[must_use]
    pub fn undefined_operator(
        aexpr_op: impl Into<AExprKind>,
        name: impl Into<OperatorName>,
        left_arg: Option<impl Into<SemScalarExpr>>,
        right_arg: Option<impl Into<SemScalarExpr>>,
    ) -> Self {
        Self::UndefinedOperator(
            aexpr_op.into(),
            name.into(),
            OptionalExpression::new(left_arg.map(Into::into).as_ref()),
            OptionalExpression::new(right_arg.map(Into::into).as_ref()),
        )
    }

    /// parameter type can not cast to function argument
    #[must_use]
    pub fn parameter_type_mismatch_for_table_function(
        name: impl Into<FullName>,
        arg_types: impl Into<ArgumentBindingCollection>,
    ) -> Self {
        Self::ParameterTypeMismatchForTableFunction(name.into(), arg_types.into())
    }

    /// specified function result set type not found
    #[track_caller]
    #[must_use]
    pub fn function_result_set_type_not_found(ret_type: impl Into<FullName>) -> Self {
        todo!("{}", ret_type.into())
    }

    /// A COALESCE argument follows a proven non-null operand.
    #[must_use]
    pub fn unreachable_coalesce_argument(
        arg_expr: impl Into<SemScalarExpr>,
        first_non_null: impl Into<SemScalarExpr>,
    ) -> Self {
        Self::UnreachableCoalesceArgument(arg_expr.into(), first_non_null.into())
    }

    /// unknown type used in coalesce
    #[must_use]
    pub fn unknown_type_in_coalesce_expr(_arg_expr: impl Into<SemScalarExpr>) -> Self {
        todo!()
    }

    /// colesce expression result type ambiguous
    #[must_use]
    pub fn coalesce_expr_type_ambiguous(
        _arg_exprs: &impl std::fmt::Debug,
        _candidates: &impl std::fmt::Debug,
        _choose: Option<&impl std::fmt::Debug>,
    ) -> Self {
        todo!()
    }

    /// all of coalesce type is not known
    #[must_use]
    pub fn coalesce_expr_type_unknown(
        arg_exprs: impl IntoIterator<Item = impl Into<SemScalarExpr>>,
    ) -> Self {
        let expressions: Vec<_> = arg_exprs.into_iter().map(Into::into).collect();
        Self::CoalesceExprTypeUnknown(ExpressionList::new(&expressions))
    }

    /// implicit cast not allowed
    #[must_use]
    pub fn function_arg_implicit_cast_not_found(
        func_name: impl Into<FullName>,
        index: usize,
        t: impl Into<TypeDefinition>,
        arg: impl Into<SemScalarExpr>,
    ) -> Self {
        Self::FunctionArgImplicitCastNotFound(func_name.into(), index, t.into(), arg.into())
    }

    /// view used as materialized view, but not a materialized view
    #[must_use]
    pub fn view_not_matview(_view_name: impl Into<ViewName>) -> Self {
        todo!()
    }

    /// operator name syntax is invalid
    #[must_use]
    pub fn operator_name_syntax(parts: &[String]) -> Self {
        Self::OperatorNameSyntax(parts.to_vec())
    }

    fn operator_name_syntax_message(parts: &[String]) -> String {
        format!(
            "operator reference requires nonempty string components for an operator and optional schema; received {} components",
            parts.len()
        )
    }

    /// Operator qualification requests an unsupported cross-database reference.
    #[must_use]
    pub fn cross_database_operator_reference(parts: &[String]) -> Self {
        Self::CrossDatabaseOperatorReference(parts.to_vec())
    }

    /// expression type not known
    #[must_use]
    pub fn expression_type_not_known(expr: impl Into<SemScalarExpr>) -> Self {
        Self::ExpressionTypeNotKnown(expr.into())
    }

    /// case when type unknown
    #[must_use]
    pub fn case_when_type_unknown(case_when_expr: impl Into<SemScalarExpr>) -> Self {
        Self::CaseWhenExprTypeUnknown(case_when_expr.into())
    }

    /// implicit cast not found
    #[must_use]
    pub fn implicit_cast_not_found(
        ty: impl Into<TypeReference>,
        result_type: impl Into<TypeReference>,
    ) -> Self {
        Self::ImplicitCastNotFound(ty.into(), result_type.into())
    }

    /// incompatible cast values
    #[must_use]
    pub fn incompatible_case_values(
        result_types: impl IntoIterator<Item = impl Into<TypeReference>>,
    ) -> Self {
        let types: Vec<_> = result_types.into_iter().map(Into::into).collect();
        Self::IncompatibleCaseValues(TypeList::new(&types))
    }

    /// unexpected dynamic type
    #[must_use]
    pub fn unexpected_dynamic_type(_sem_type: impl Into<TypeDefinition>) -> Self {
        todo!()
    }

    /// table not have column
    #[must_use]
    pub fn table_not_have_column_for_derived_column_name() -> Self {
        todo!()
    }

    /// cte not have column
    #[must_use]
    pub fn cte_not_have_column_for_derived_column_name() -> Self {
        todo!()
    }

    /// subquery not have column
    #[must_use]
    pub const fn subquery_not_have_column_for_derived_column_name() -> Self {
        Self::SubQueryNotHaveColumnForDerivedColumnName
    }

    /// Diagnostic foreign key column type mismatch.
    #[must_use]
    pub fn foreign_key_column_type_mismatch(
        _fk_table_name: impl Into<TableName>,
        _fk_column_name: impl Into<ColumnName>,
        _fk_column_type: impl Into<TypeReference>,
        _pk_table_name: impl Into<TableName>,
        _pk_column_name: impl Into<ColumnName>,
        _pk_column_type: impl Into<TypeReference>,
    ) -> Self {
        todo!()
    }

    #[cfg(feature = "sqlite")]
    /// Diagnostic sqlite ignores match option in fk constraint.
    #[must_use]
    pub fn sqlite_ignores_match_option_in_fk_constraint(
        _table_name: impl Into<TableName>,
        _column_name: impl Into<ColumnName>,
        _name: &str,
    ) -> Self {
        todo!()
    }
}

#[cfg(test)]
mod derived_column_diagnostic_tests {
    use crate::analysis_problem::{AnalysisProblem, DiagnosticMessage, DiagnosticSeverity};

    #[rstest::rstest]
    #[case::json_text(false)]
    #[case::json_value(true)]
    fn derived_column_error_survives_transport(#[case] through_value: bool) {
        let problem = AnalysisProblem::subquery_not_have_column_for_derived_column_name();
        let restored: AnalysisProblem = if through_value {
            let value = ::serde_json::to_value(&problem).unwrap();
            ::serde_json::from_value(value).unwrap()
        } else {
            let text = ::serde_json::to_string(&problem).unwrap();
            ::serde_json::from_str(&text).unwrap()
        };
        assert_eq!(
            restored.code(),
            "sub_query_not_have_column_for_derived_column_name"
        );
        assert_eq!(restored.severity(), DiagnosticSeverity::Error);
        assert_eq!(
            restored.diagnostic_message(),
            "subquery has no column for the derived column name"
        );
    }
}

#[cfg(test)]
mod coalesce_diagnostic_tests {
    use crate::analysis_problem::SemScalarExpr;

    use crate::analysis_problem::{AnalysisProblem, DiagnosticSeverity};

    #[test]
    fn unreachable_argument_is_a_serializable_warning() {
        let later = SemScalarExpr::new("literal", None, None);
        let first = SemScalarExpr::new("literal", None, Some(true));
        let problem = AnalysisProblem::unreachable_coalesce_argument(&later, &first);
        assert_eq!(problem.code(), "unreachable_coalesce_argument");
        assert_eq!(problem.severity(), DiagnosticSeverity::Warning);
        assert!(problem.render_metadata().is_some());
        let encoded = ::serde_json::to_string(&problem).unwrap();
        let restored: AnalysisProblem = ::serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.code(), problem.code());
        assert_eq!(restored.severity(), problem.severity());
    }
}

#[cfg(test)]
mod test_transport {
    use crate::analysis_problem::{
        AnalysisProblem, DiagnosticMessage, DiagnosticSeverity, StringSpan,
    };

    #[test]
    fn transports_typed_diagnostic_without_source_or_rendered_output() {
        let problem = AnalysisProblem::domain_base_type_not_found(
            "public.domain",
            "missing",
            StringSpan::new(12, 7),
        );
        let encoded = ::serde_json::to_string(&problem).unwrap();
        let restored: AnalysisProblem = ::serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.code(), "domain_base_type_not_found");
        assert_eq!(restored.severity(), DiagnosticSeverity::Error);
        assert_eq!(
            restored.statement_relative_span(),
            Some(StringSpan::new(12, 7))
        );
        let metadata = restored.render_metadata().unwrap();
        assert_eq!(metadata.message(), "Domain base type not found");
        assert_eq!(metadata.labels()[0].message(), "base type name");
    }

    #[test]
    fn unsupported_rendering_remains_explicit_after_transport() {
        let problem = AnalysisProblem::extension_not_found("missing");
        let encoded = ::serde_json::to_string(&problem).unwrap();
        let restored: AnalysisProblem = ::serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.code(), "extension_not_found");
        assert!(restored.render_metadata().is_none());
        assert!(restored.statement_relative_span().is_none());
        assert_eq!(
            restored.diagnostic_message(),
            "extension not found: missing"
        );
    }
}

/// A query-input or analysis-capability failure, distinct from semantic inference.
#[derive(Clone, Debug, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub struct QueryAnalysisProblem {
    stage: QueryAnalysisStage,
    message: String,
}
impl QueryAnalysisProblem {
    /// Preserve a stage-specific failure without reclassifying it as a type-hint problem.
    #[must_use]
    pub fn new(stage: QueryAnalysisStage, message: &str) -> Self {
        Self {
            stage,
            message: message.to_owned(),
        }
    }
    /// Stable failure stage code.
    #[must_use]
    pub const fn code(&self) -> &str {
        self.stage.code()
    }
    /// Original failure explanation.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}
impl DiagnosticMessage for QueryAnalysisProblem {
    fn diagnostic_message(&self) -> String {
        self.message.clone()
    }
}
impl AnalysisProblem {
    /// Report an input or analysis capability failure.
    #[must_use]
    pub fn query_analysis(stage: QueryAnalysisStage, message: &str) -> Self {
        Self::QueryAnalysis(QueryAnalysisProblem::new(stage, message))
    }
    /// Report an application input binding whose inference did not establish one type.
    #[must_use]
    pub fn parameter_type_unresolved(index: u32) -> Self {
        Self::ParameterTypeUnresolved(ParameterBindingAmbiguity::new(index, &[]))
    }

    /// Report a use that rejects an already selected application input type.
    #[must_use]
    pub fn parameter_binding_conflict(
        index: u32,
        selected: &TypeReference,
        required: &[TypeReference],
    ) -> Self {
        Self::ParameterConstraint(ParameterConstraintProblem::binding_conflict(
            index, selected, required,
        ))
    }

    /// Report the retained local application binding candidates.
    #[must_use]
    pub fn parameter_binding_ambiguous(index: u32, candidates: &[TypeReference]) -> Self {
        Self::ParameterTypeUnresolved(ParameterBindingAmbiguity::new(index, candidates))
    }
}

/// Structured failure stage; kept distinct from semantic name/type diagnostics.
#[derive(Clone, Copy, Debug, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum QueryAnalysisStage {
    /// Parse capability or input failure.
    Parse,
    /// Realization capability or input failure.
    Realization,
    /// Hint capability or input failure.
    Hint,
    /// Statement capability or input failure.
    Statement,
    /// Analysis capability or input failure.
    Analysis,
    /// Deparse capability or input failure.
    Deparse,
}
impl QueryAnalysisStage {
    /// Identify the parse stage.
    #[must_use]
    pub const fn parse() -> Self {
        Self::Parse
    }
    /// Identify the realization stage.
    #[must_use]
    pub const fn realization() -> Self {
        Self::Realization
    }
    /// Identify the hint stage.
    #[must_use]
    pub const fn hint() -> Self {
        Self::Hint
    }
    /// Identify the statement stage.
    #[must_use]
    pub const fn statement() -> Self {
        Self::Statement
    }
    /// Identify the analysis stage.
    #[must_use]
    pub const fn analysis() -> Self {
        Self::Analysis
    }
    /// Identify the deparse stage.
    #[must_use]
    pub const fn deparse() -> Self {
        Self::Deparse
    }
    const fn code(self) -> &'static str {
        match self {
            Self::Parse => "query_parse",
            Self::Realization => "query_realization",
            Self::Hint => "invalid_parameter_hint",
            Self::Statement => "unsupported_statement",
            Self::Analysis => "query_analysis",
            Self::Deparse => "query_deparse",
        }
    }
}
