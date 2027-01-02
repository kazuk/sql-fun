#![doc = include_str!("sem.md")]

mod activation;
mod alter_column;
mod alter_column_definition;
mod alter_column_type;
mod alter_constraint;
mod alter_function;
mod alter_index;
mod alter_owner;
mod alter_procedure;
mod alter_seq;
mod alter_table;
mod analysis_state;
mod ast;
mod cast;
mod cast_resolution;
mod client_type;
mod collation_ddl;
mod column_addition;
mod column_constraints;
mod column_drop;
mod column_rename;
mod common_type;
mod conflict_info;
mod conflict_masters;
mod constraint;
mod conversion_encoding;
mod create_access_method;
mod create_base_type;
mod create_comp_type;
mod create_conversion;
mod create_domain;
mod create_enum_type;
mod create_event_trigger;
mod create_foreign_data_wrapper;
mod create_foreign_server;
mod create_foreign_table;
mod create_function;
mod create_index;
mod create_language;
mod create_operator;
mod create_operator_class;
mod create_rule;
mod create_schema;
mod create_seq;
mod create_table;
mod create_table_as;
mod create_text_search_configuration;
mod create_text_search_dictionary;
mod create_text_search_parser;
mod create_text_search_template;
mod create_trigger;
mod create_view;
mod cte;
mod cursor_info;
mod data_source;
mod declaration_collation;
mod def_elem;
mod definition;
mod delete_statement;
mod deprecated_lint;
mod dml_target;
mod drop_cast;
mod drop_conversion;
mod drop_extension;
mod drop_foreign_data_wrapper;
mod drop_function;
mod drop_index;
mod drop_operator_class;
mod drop_procedure;
mod drop_rule_ast;
mod drop_schema;
mod drop_sequence;
mod drop_trigger;
mod drop_type;
mod drop_view;
mod engine_features;
mod extension_membership;
mod foreign_key_target;
mod from_clause;
mod insert_statement;
mod mapping;
mod merge_statement;
mod name_analysis;
mod object_info;
mod operator_family;
mod operators;
mod overload_rank;
mod ownership;
mod parameter_constraints;
mod parameter_resolution;
mod partition_indexes;
mod pg_type;
mod privileges;
pub mod problem;
mod procedure_call;
mod query;
mod query_access;
mod query_metadata;
mod relation_alteration;
mod rename_schema;
mod replica_identity;
mod resolution;
mod resolved_types;
mod row_security;
mod sampling_method;
mod scalar_expr;
mod search_path;
mod select_statement;
mod sem_ast_analysis;
mod source_flag;
mod sqlite_maintenance;
mod storage_setting;
mod table_expression;
mod tablespace;

mod top_level_statement;
mod transform;
mod traversal;
mod type_system;
mod update_statement;
mod user_mapping;
mod variable_set;
mod view_definition;
mod view_write;
mod wildcard_expansion;
mod with_typmod;

pub(crate) use self::{
    create_function::{FunctionDeclarationOutcome, ProcedureMetadata},
    create_operator::{OperatorSettings, PendingOperatorLink},
};

pub(crate) use self::{
    create_rule::{visit_rule_body, walk_rule},
    create_text_search_parser::TextSearchParserCallbackKind,
    mapping::DictionaryReferences,
};

pub use self::{
    activation::{
        ActivationChange, ActivationIdentity, ActivationMode, ActivationOutcome, ActivationSelector,
    },
    alter_column::{
        AlterColumnAttributes, ColumnAttributeAction, ColumnAttributeBinding,
        ColumnAttributeOption, ColumnStatisticsTarget,
    },
    alter_column_definition::AlterColumnDefinition,
    alter_column_type::{AlterColumnType, ColumnTypeConversion},
    alter_constraint::{
        AlterConstraint, ConstraintAction, ConstraintChangeOutcome, ConstraintTarget,
        DropConstraintOptions,
    },
    alter_function::{AlterFunction, FunctionVolatility, ParallelSafety},
    alter_index::{
        AlterIndex, IndexAlteration, IndexExtensionChange, IndexStatisticsChange,
        IndexStorageChange, IndexStorageParameter, IndexTablespaceChange, IndexTablespaceMove,
        IndexTarget,
    },
    alter_owner::{AlterOwner, OwnershipArgumentFailure, OwnershipLookup},
    alter_procedure::{AlterProcedure, ProcedureAction, ProcedureAttribute, ProcedureSetting},
    alter_seq::{
        AlterSequence, SequenceDependency, SequenceLookup, SequenceRename, SequenceSchemaMove,
    },
    alter_table::{AlterTable, AlterView, IndexRename, ViewAlterRejection},
    analysis_state::AnalysisState,
    cast::{CastContext, CastDefinition, CastMethod, CreateCast, ResolvedCast},
    cast_resolution::CastResolution,
    client_type::parse_client_type,
    collation_ddl::{CreateCollation, DropCollation},
    column_addition::ColumnAddition,
    column_constraints::{
        AttrDeferrabilityColumnConstraint, AttrDeferredColumnConstraint,
        AttrImmediateColumnConstraint, CheckColumnConstraint, CollateColumnConstraint,
        ColumnConstraint, ColumnConstraintKind, ColumnConstraintTrait, ColumnNullabilityConstraint,
        DefaultColumnConstraint, ExclusionColumnConstraint, ForeignKeyColumnConstraint,
        GeneratedColumnConstraint, IdentityColumnConstraint, PrimaryKeyColumnConstraint,
        UniqueColumnConstraint,
    },
    column_drop::{
        ColumnDrop, ColumnDropOutcome, DropDependency, DropDependencyDecision, DropDependencyKind,
        DropKnowledgeGap,
    },
    column_rename::ColumnRename,
    conflict_info::{CatalogNameLookup, ConflictArbiterInference},
    conflict_masters::{
        CatalogTypeIdentity, CollationDefinition, CollationIdentity, DatabaseCollation,
        OperatorClassDefinition, OperatorClassId, OperatorFamilyIdentity,
    },
    constraint::{
        CheckConstraint, Constraint, ExclusionConstraint, ExclusionOperator, ForeignKeyConstraint,
        PrimaryKeyConstraint, UniqueConstraint,
    },
    conversion_encoding::{DefaultConversionKey, Encoding, EncodingPair},
    create_access_method::{AccessMethodDefinition, CreateAccessMethod},
    create_base_type::{
        BaseTypeDeclaration, BaseTypeSetting, BaseTypeSettingValue, BaseTypeSettingsChange,
        RejectedBaseType,
    },
    create_comp_type::{CompositeFieldCollection, CompositeFieldDefinition, CreateCompositeType},
    create_conversion::{ConversionDefinition, ConversionFailure, ConversionId, CreateConversion},
    create_domain::CreateDomain,
    create_enum_type::{CreateEnum, EnumLabelAlteration},
    create_event_trigger::{
        CreateEventTrigger, EventTriggerChange, EventTriggerDefinition, EventTriggerEvent,
    },
    create_foreign_data_wrapper::{CreateForeignDataWrapper, FdwRoutineBinding, FdwRoutineOutcome},
    create_foreign_server::{
        CreateForeignServer, ForeignServerDeclaration, ForeignServerDefinition,
        ServerWrapperResolution,
    },
    create_foreign_table::{
        AlterForeignTable, CreateForeignTable, ForeignAction, ForeignActions, ForeignAlterProblem,
        ForeignOperation, ForeignOptionChange, ForeignTableDefinition, ForeignTableId,
        ForeignTableTarget, MissingForeignServer,
    },
    create_function::{AggregateSupport, CreateFunction},
    create_index::{
        CreateIndex, IndexElement, IndexElementWithOrder, IndexId, IndexStorageValue,
        IndexTargetBinding, SortOrder,
    },
    create_language::{CreateLanguage, LanguageDefinition},
    create_operator::{
        AlterOperator, CascadeRemoval, CascadeTarget, CreateOperator, DropOperator,
        DropOperatorTarget, EstimatorSetting, OperatorId, OperatorIdentity, OperatorLinks,
        OperatorOperands,
    },
    create_operator_class::{ClassFailure, CreateOperatorClass},
    create_rule::{CreateRule, RuleDependencies, RuleEvent, RuleIdentity},
    create_schema::CreateSchema,
    create_seq::{CreateSequence, SequenceId},
    create_table::{
        ColumnCollation, ColumnCollection, ColumnDefinition, CreateTable, DropTable,
        InheritanceChange, InheritanceProblem, PartitionChange, PartitionChild,
        PreparedTableCreation, RangeComponent, TableId, TablePartitionBound, TypedTableChange,
    },
    create_table_as::CreateTableAs,
    create_text_search_configuration::{
        ConfigurationSource, CreateTextSearchConfiguration, TextSearchConfigurationDefinition,
        TextSearchConfigurationFailure, TextSearchConfigurationId,
    },
    create_text_search_dictionary::{
        CreateTextSearchDictionary, TextSearchDictionaryDefinition, TextSearchDictionaryFailure,
        TextSearchDictionaryId,
    },
    create_text_search_parser::{
        CreateTextSearchParser, TextSearchParserDefinition, TextSearchParserFailure,
        TextSearchParserId, TextSearchParserOption,
    },
    create_text_search_template::{
        CreateTextSearchTemplate, TextSearchTemplateDefinition, TextSearchTemplateFailure,
        TextSearchTemplateId, TextSearchTemplateOption,
    },
    create_trigger::{
        CreateTrigger, TriggerBody, TriggerConstraint, TriggerDependencies, TriggerEvent,
        TriggerEventColumn, TriggerFunction, TriggerGranularity, TriggerIdentity, TriggerTiming,
        TriggerTransition,
    },
    create_view::CreateView,
    cte::{CteStatement, WithClause},
    cursor_info::CursorInfo,
    data_source::{
        AliasSpec, DataSource, DataSourceRowFunctions, DataSourceRowsFromFunc,
        DeferredTableFunction, JoinKind, JsonTableSource, MergeRecordDataSource, MergeRecordRole,
        Nullable, SamplingInput, TableSampleSource, XmlTableSource,
    },
    declaration_collation::DeclarationCollation,
    def_elem::DefElemKey,
    delete_statement::{
        DeleteCursor, DeleteRowColumn, DeleteRowVersion, DeleteStatement, ViewDeleteSupport,
    },
    deprecated_lint::{DeprecatedObservation, DeprecatedObservations},
    dml_target::{DmlTarget, DmlViewTarget},
    drop_cast::DropCast,
    drop_conversion::DropConversion,
    drop_extension::DropExtension,
    drop_foreign_data_wrapper::DropForeignDataWrapper,
    drop_function::{DropFunction, RemovalCause as ViewDropCause},
    drop_index::{DropIndex, DropIndexTarget},
    drop_operator_class::DropOperatorClass,
    drop_procedure::DropProcedure,
    drop_schema::{DropSchema, SchemaTarget},
    drop_sequence::{DropSequence, DropSequenceLookup, DropSequenceTarget},
    drop_trigger::DropTrigger,
    drop_type::DropType,
    drop_view::{DropView, DropViewLookup, DropViewTarget},
    extension_membership::{ExtensionMembershipChange, ExtensionMembershipRejection},
    from_clause::FromClause,
    insert_statement::{
        InsertArbiter, InsertArbiterLookup, InsertConflict, InsertConstraintKind,
        InsertConstraintLookup, InsertInferenceModifiers, InsertSource, InsertStatement,
        InsertTarget, InsertValue, ViewInsertSupport, ViewSourceArbiter,
    },
    mapping::{AlterTextSearchConfiguration, MappingFailure, MappingOperation, MappingState},
    merge_statement::{
        MergeAction, MergeInsert, MergeMatchKind, MergeStatement, MergeUpdate, MergeWhen,
        ViewMergeSupport, ViewMergeTriggers,
    },
    object_info::Kind,
    operator_family::{
        AlterOperatorFamily, CreateOperatorFamily, DropOperatorFamily, OperatorFamily,
        OperatorFamilyId, OperatorFamilyKey, OperatorFamilyMember,
    },
    operators::{
        BinaryOperatorDefinition, OperatorDefinition, OperatorKind, UnaryOperatorDefinition,
    },
    ownership::{
        OwnedObjectDefinition, OwnerSpecification, OwnershipIdentity, OwnershipIdentityLegacy, Role,
    },
    parameter_constraints::{InputTypeConstraint, ParameterConstraint, ParameterConstraints},
    partition_indexes::PartitionIndexPlan,
    pg_type::{
        ArrayTypeDefinition, BaseTypeOptions, BoundTypeReference, BuiltinTypeDefinition,
        PgBuiltInType, PhysicalTypeLayout, ShellTypeDefinition, TypeCategory, TypeDefinition,
        TypeKind, TypeReference, TypeStorage,
    },
    privileges::{
        DeclaredPrivilege, ObjectPrivilegeChange, ObjectPrivilegeDeclaration, PrivilegeOperation,
        PrivilegeRole, RoleMembershipDeclaration,
    },
    problem::{AnalysisProblem, ParameterConstraintProblem, QueryProblem, TableFunctionProblem},
    procedure_call::{ProcedureBinding, ProcedureCall, ProcedureCandidate},
    query::{
        FunctionModifiers, QueryCte, QueryFrame, QueryFrameBound, QueryGrouping, QueryLock,
        QueryName, QueryNameResolution, QueryOrder, QueryWindow, ResolvedOperator, SelectClauses,
        SelectDestination, SemanticQuery, SemanticValues,
    },
    query_access::{AccessObjectKind, AccessRecord, QueryAccess},
    query_metadata::QueryMetadata,
    relation_alteration::{TableAlterRequest, TypeRename},
    rename_schema::RenameSchema,
    replica_identity::{ReplicaIdentity, ReplicaIdentityChange, ReplicaIdentityOutcome},
    resolved_types::ResolvedTypes,
    row_security::{RowSecurityAction, RowSecurityChange, RowSecurityOutcome},
    sampling_method::{SamplingMethod, SamplingMethodLookup},
    scalar_expr::{
        ArithExpr, ArrayExpr, ArraySubqueryExpr, ArraySubscript, ArraySubscripts, BooleanExpr,
        CaseExpr, CaseWhen, CoalesceExpr, CollateExpr, ColumnReferenceExpr, ConstrainedExpr,
        CteColumnRef, DistinctExpr, DocumentScalarExpr, ExistsExpr, FuncCallArgs, FuncCallExpr,
        FunctionBinding, GroupingArgument, GroupingExpr, ImplicitCastExpr, IndirectionExpr,
        MembershipComparison, MembershipExpr, MergeRecordColumnRef, MinMaxExpr, NamedArgExpr,
        NullTestExpr, OutputColumnRef, ParamRef, QualifiedColumnFailure, RaiseExpr,
        ScalarAnalysisContext, ScalarConstExpr, SemScalarExpr, SqlValueExpr, SqliteLikeExpr,
        SubLinkExpr, SubQueryColumnRef, SystemColumnRef, TableColumnRef, TruthTestExpr,
        TypeCastExpr, WholeRowExpr,
    },
    select_statement::{
        ResultColumnCollection, SelectStatement, SetOperationKind, SetOperationQuery,
    },
    sqlite_maintenance::{
        AnalyzeTarget, OptimizeIndexSelection, OptimizeIndexTarget, ReindexSelection,
        ReindexTarget, RejectedMaintenance, SqliteMaintenance, VacuumOperation,
    },
    tablespace::{TablespaceChange, TablespaceReference},
    transform::{CreateTransform, TransformDefinition, TransformIdentity, TransformRoutine},
    type_system::{
        ExactFunction, FunctionOverloadCollection, FunctionParam, OverloadVariant,
        SimpleInferResult,
    },
    update_statement::{
        UpdateAssignment, UpdateCursor, UpdateQueryValue, UpdateStatement, UpdateValue,
        ViewUpdateSupport,
    },
    user_mapping::{
        MappingEffect, MappingTarget, UnresolvedMapping, UserMappingChange, UserMappingIdentity,
    },
    variable_set::{SearchPathAssignment, SearchPathValue, VariableSet},
    view_definition::{ViewCheckOption, ViewColumnLineage, ViewOption},
    view_write::{ViewAssignmentColumn, ViewWriteEvaluation, ViewWriteSupport},
    wildcard_expansion::{WildcardExpansion, WildcardExpansionCollection, WildcardRewriteError},
    with_typmod::WithTypmod,
};
pub(crate) use self::{
    alter_index::IndexStorageTarget,
    alter_table::AlterObjSubCommand,
    cast::CastFunction,
    column_constraints::{ColumnConstraintView, CreateNullability, DeclaredNullability},
    common_type::CommonType,
    conflict_info::infer_from_catalog,
    conflict_masters::{OperatorClasses, lookup_collation, lookup_operator_class},
    constraint::{
        ConstraintNames, InlineForeignKey, PartitionConstraints, PendingForeignKey,
        TableConstraintView, TableConstraints, TableForeignKey,
    },
    create_foreign_table::{
        DestinationRow, ForeignActionStep, ForeignChecks, ForeignColumnOptions,
        bind_foreign_expressions,
    },
    create_index::{
        ForeignKeyCandidate, IndexAdoptionRejection, IndexElementCollection, IndexTargetBehavior,
    },
    create_seq::{GeneratedSequenceView, SequenceOwnership, TableGeneratedSequences},
    create_table::{
        ChildRow, GeneratedSequence, InheritanceRow, InheritedDeclarations, PartitionRow, Relation,
        Strategy as PartitionStrategy,
    },
    create_trigger::{TriggerRelation, visit_trigger_program_references, visit_trigger_references},
    data_source::{
        DeclaredOutput, JoinUsingClause, JsonTableColumn, ProjectionColumn, TableFunctionOutput,
        WildcardProjection, XmlNamespace, XmlOperand, XmlTableColumn,
    },
    delete_statement::{DeleteDestination, DeletePredicate},
    drop_function::RemovalCause,
    engine_features::EngineFeatureValidation,
    foreign_key_target::{ForeignKeyIndexScope, ForeignKeyRef, ForeignKeyTarget, SupportingIndex},
    insert_statement::{
        InsertClauseSemantics, InsertClauseValues, InsertDestination, InsertTargetCollection,
        InsertValueCollection,
    },
    merge_statement::{MergeDestination, MergeWhenCollection},
    operator_family::{
        FamilyMember, FamilySlot, MemberObject, MemberOwner, OperatorFamilyStrategy,
        load_operator_families,
    },
    operators::OperatorDependents,
    overload_rank::OverloadRank,
    ownership::{OwnedObjectDefinitions, OwnerMatch, model_definitions},
    parameter_constraints::{
        ConstraintGraph, ConstraintMemo, SignatureAlternative, array_cast_ranks,
    },
    parameter_resolution::{ParameterResolution, Signature},
    partition_indexes::PartitionIndexAction,
    pg_type::deserialize_collatable,
    relation_alteration::{DescendantChange, RelationAlteration},
    resolution::ResolutionFailure,
    scalar_expr::{
        DocumentFormat, DocumentOption, ReferenceCapture, SqliteCaseBuilder, WholeRowFields,
    },
    search_path::{
        DatabaseNameError, expand_operator_search_path, expand_relation_search_path,
        expand_search_path_inst, expand_type_search_path, operator_search_keys,
        postgres_local_name,
    },
    select_statement::{ResultColumn, SelectStatementNode},
    table_expression::{DependencyExpression, TableExpression},
    tablespace::{TablespaceCreation, TablespaceOptionsChange, TablespaceUpdate},
    traversal::{
        ColumnReferenceKind, ColumnRenamer, RelationRenamer, SemanticVisitor, SemanticVisitorMut,
        TypeReferences, optional,
    },
    type_system::ArgumentBindingCollection,
    update_statement::{UpdateAssignmentCollection, UpdateDestination, UpdatePredicate},
    view_write::automatic_view_source,
    wildcard_expansion::{
        WildcardQualifier, WildcardQualifiers, WildcardRowsFunction, WildcardRowsProjection,
        WildcardRowsSource, WildcardRowsSources, WildcardSourceProjection, WildcardTypedRecord,
    },
};
#[cfg(test)]
pub(crate) use self::{parameter_resolution::inference_runs, search_path::search_schemas};
pub use crate::{
    AstAndContextPair,
    catalog_objects::ViewId,
    create_access_method::AccessMethodKind,
    error::AnalysisError,
    event_trigger::{EventTriggerAction, EventTriggerDrop, EventTriggerMode},
    operator_lookup::OperatorLookupService,
};
pub(crate) use crate::{catalog_objects::TableDeclaration, stack::with_stack};
pub use ::sql_fun_core::AccessKind;

use crate::{
    StringSpan,
    ast::{Comment as AstComment, DropBehavior, Extension as AstExtension, ObjectKind},
    context::{AlterTableApplicationError, ParseContext},
    names::FullName,
};

use std::{fmt::Debug, path::Path};

/// A retained handle to a source file registered by a schema context.
#[derive(Debug, Clone)]
pub(crate) struct SourceFileHandle(std::sync::Arc<std::path::Path>);

impl SourceFileHandle {
    pub(crate) fn new(path: &std::path::Path) -> Self {
        Self(std::sync::Arc::from(path))
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

/// source path and span pair
#[derive(Debug, Clone)]
pub struct SourcePathWithSpan {
    source_file: SourceFileHandle,
    span: StringSpan,
}

impl SourcePathWithSpan {
    /// create instance
    pub fn new<P>(path: P, span: &StringSpan) -> Self
    where
        P: AsRef<Path>,
    {
        Self::in_file(&SourceFileHandle::new(path.as_ref()), *span)
    }

    pub(crate) fn in_file(source_file: &SourceFileHandle, span: StringSpan) -> Self {
        Self {
            source_file: source_file.clone(),
            span,
        }
    }

    pub(crate) fn append_distinct(&self, history: &mut Vec<Self>) {
        if history.last().is_none_or(|last| {
            last.source_path() != self.source_path() || last.span() != self.span()
        }) {
            history.push(self.clone());
        }
    }

    /// get a source path
    pub fn source_path(&self) -> &Path {
        self.source_file.path()
    }

    /// get a source span
    pub const fn span(&self) -> &StringSpan {
        &self.span
    }
}

/// constraint related schema change
#[derive(Debug, Clone)]
pub enum ImplicitChange {
    /// create an index
    CreateIndex(CreateIndex),
}

impl ImplicitChange {
    pub(crate) fn into_index(self) -> CreateIndex {
        match self {
            Self::CreateIndex(index) => index,
        }
    }
}
impl From<CreateIndex> for ImplicitChange {
    fn from(value: CreateIndex) -> Self {
        Self::CreateIndex(value)
    }
}

/// Semantic AST for top-level statement
#[derive(Debug, Clone)]
pub enum SemAst {
    /// PostgreSQL procedure invocation.
    Call(Box<ProcedureCall>),
    /// A PostgreSQL DO statement with opaque contents and no modeled catalog effects.
    Do,
    /// An analyzed PostgreSQL operator declaration.
    CreateOperator(Box<CreateOperator>),
    /// An analyzed PostgreSQL transform declaration.
    CreateTransform(Box<CreateTransform>),
    /// A PostgreSQL cast declaration.
    CreateCast(Box<CreateCast>),
    /// PostgreSQL procedural language declaration.
    CreateLanguage(Box<CreateLanguage>),
    /// PostgreSQL ALTER OPERATOR SET.
    AlterOperator(Box<AlterOperator>),
    /// A resolved CREATE TRIGGER statement.
    CreateTrigger(Box<CreateTrigger>),
    /// Analyzed PostgreSQL access-method declaration.
    CreateAccessMethod(Box<CreateAccessMethod>),
    /// A PostgreSQL tablespace declaration, alteration, or removal.
    Tablespace(Box<TablespaceChange>),
    /// PostgreSQL text search template declaration.
    CreateTextSearchTemplate(Box<CreateTextSearchTemplate>),
    /// PostgreSQL text search parser declaration.
    CreateTextSearchParser(Box<CreateTextSearchParser>),
    /// An encoding conversion declaration and its catalog outcome.
    CreateConversion(Box<CreateConversion>),
    /// PostgreSQL CREATE COLLATION.
    CreateCollation(Box<CreateCollation>),
    /// PostgreSQL DROP COLLATION.
    DropCollation(Box<DropCollation>),
    /// PostgreSQL DROP OPERATOR CLASS.
    DropOperatorClass(Box<DropOperatorClass>),
    /// PostgreSQL DROP OPERATOR FAMILY.
    DropOperatorFamily(Box<DropOperatorFamily>),
    /// PostgreSQL CREATE TEXT SEARCH CONFIGURATION declaration.
    CreateTextSearchConfiguration(Box<CreateTextSearchConfiguration>),
    /// PostgreSQL text search configuration mapping change.
    AlterTextSearchConfiguration(Box<AlterTextSearchConfiguration>),
    /// PostgreSQL CREATE TEXT SEARCH DICTIONARY declaration.
    CreateTextSearchDictionary(Box<CreateTextSearchDictionary>),
    /// PostgreSQL operator class declaration.
    CreateOperatorClass(Box<CreateOperatorClass>),
    /// PostgreSQL operator family declaration.
    CreateOperatorFamily(Box<CreateOperatorFamily>),
    /// PostgreSQL operator family membership change.
    AlterOperatorFamily(Box<AlterOperatorFamily>),
    /// An analyzed PostgreSQL event trigger modification or removal.
    EventTriggerChange(Box<EventTriggerChange>),
    /// An analyzed PostgreSQL event trigger declaration.
    CreateEventTrigger(Box<CreateEventTrigger>),
    /// An analyzed PostgreSQL foreign-data wrapper declaration.
    CreateForeignDataWrapper(Box<CreateForeignDataWrapper>),
    /// Analyzed foreign relation.
    CreateForeignTable(Box<CreateForeignTable>),
    /// Analyzed changes to an existing foreign table.
    AlterForeignTable(Box<AlterForeignTable>),
    /// Foreign server declaration.
    CreateForeignServer(Box<CreateForeignServer>),
    /// Analyzed user mapping operation.
    UserMapping(Box<UserMappingChange>),
    /// Resolved DROP TRIGGER, including explicit IF EXISTS no-op outcomes.
    DropTrigger(DropTrigger),
    /// SQLite maintenance operation.
    SqliteMaintenance(Box<SqliteMaintenance>),
    /// Analyzed PostgreSQL CREATE RULE.
    CreateRule(Box<CreateRule>),
    /// Resolved PostgreSQL DROP RULE.
    DropRule(DropRule),
    /// A statement whose semantic resolution failed recoverably.
    /// Diagnostics are retained by the context; no catalog definition is applied.
    UnresolvedStatement,

    /// `alter owner` statement
    AlterOwner(AlterOwner),

    /// A resolved object privilege declaration.
    ObjectPrivileges(ObjectPrivilegeChange),

    /// An analyzed extension membership declaration.
    ExtensionMembership(Box<ExtensionMembershipChange>),

    /// A resolved role membership declaration.
    RoleMembership(RoleMembershipDeclaration),

    /// `alter sequence` statement
    AlterSequence(AlterSequence),
    /// Analyzed ALTER INDEX, including rejected and skipped alterations.
    AlterIndex(Box<AlterIndex>),

    /// `alter table` statement
    AlterTable(AlterTable),

    /// `alter view` statement
    AlterView(AlterView),

    /// `comment` statement
    Comment(Comment),

    /// `create type` (composite type variant) statement
    CreateCompType(CreateCompositeType),

    /// `create type` (enum type variant) statement
    CreateEnum(CreateEnum),

    /// PostgreSQL shell or completed base type declaration.
    CreateBaseType(Box<BaseTypeDeclaration>),

    /// A PostgreSQL shell or base declaration that cannot be applied.
    RejectedBaseType(RejectedBaseType),

    /// An analyzed PostgreSQL base-type settings change.
    AlterTypeSettings(Box<BaseTypeSettingsChange>),
    /// A PostgreSQL type rename or schema move, including rejected changes.
    RenameType(TypeRename),
    /// A PostgreSQL enum label alteration.
    AlterEnum(EnumLabelAlteration),

    /// `create function` / `create procedure` statement
    CreateFunction(CreateFunction),

    /// `create domain` statement
    CreateDomain(CreateDomain),

    /// `create schema` statement
    CreateSchema(CreateSchema),

    /// `create sequence` statement
    CreateSequence(CreateSequence),

    /// `create table` statement
    CreateTable(CreateTable),

    /// `create materialized view` etc.
    CreateTableAs(CreateTableAs),

    /// `drop table` statement
    DropTable(DropTable),
    /// Analyzed PostgreSQL ALTER FUNCTION attribute change.
    AlterFunction(AlterFunction),
    /// PostgreSQL ALTER PROCEDURE.
    AlterProcedure(AlterProcedure),
    /// Analyzed PostgreSQL DROP OPERATOR.
    DropOperator(Box<DropOperator>),
    /// An analyzed PostgreSQL DROP CAST statement.
    DropCast(Box<DropCast>),
    /// Analyzed PostgreSQL DROP FUNCTION.
    DropFunction(DropFunction),
    /// PostgreSQL DROP PROCEDURE.
    DropProcedure(DropProcedure),
    /// PostgreSQL DROP VIEW.
    DropView(DropView),
    /// PostgreSQL sequence removal.
    DropSequence(DropSequence),
    /// Analyzed PostgreSQL foreign-data wrapper removal.
    DropForeignDataWrapper(DropForeignDataWrapper),
    /// A PostgreSQL conversion removal.
    DropConversion(DropConversion),
    /// Analyzed PostgreSQL extension removal.
    DropExtension(DropExtension),
    /// Analyzed PostgreSQL index removal.
    DropIndex(DropIndex),
    /// PostgreSQL schema rename.
    RenameSchema(RenameSchema),
    /// Analyzed PostgreSQL schema removal.
    DropSchema(DropSchema),
    /// A PostgreSQL DROP TYPE or DROP DOMAIN statement.
    DropType(DropType),
    /// Analyzed PostgreSQL DROP MATERIALIZED VIEW.
    DropMaterializedView(DropView),

    /// `create view` statement
    CreateView(CreateView),

    /// A bound catalog change affecting view write capabilities.

    /// `create index` statement
    CreateIndex(CreateIndex),

    /// `select` statement
    SelectStatement(SelectStatement),

    /// `insert` statement
    InsertStatement(InsertStatement),

    /// `update` statement
    UpdateStatement(UpdateStatement),

    /// `delete` statement
    DeleteStatement(DeleteStatement),

    /// `merge` statement
    MergeStatement(MergeStatement),

    /// `create extension` statement
    CreateExtension(CreateExtension),

    /// variable set statement
    VariableSet(VariableSet),
    /// PostgreSQL search path assignment retained without changing the analysis session.
    SetSearchPath(SearchPathAssignment),
}

impl SemAst {
    pub(crate) fn tablespace(change: TablespaceChange) -> Self {
        Self::Tablespace(Box::new(change))
    }

    pub(crate) const fn drop_procedure(statement: DropProcedure) -> Self {
        Self::DropProcedure(statement)
    }

    /// The analyzed procedure drop, including unsuccessful target lookups.
    pub const fn as_drop_procedure(&self) -> Option<&DropProcedure> {
        if let Self::DropProcedure(statement) = self {
            Some(statement)
        } else {
            None
        }
    }

    pub(crate) const fn alter_procedure(statement: AlterProcedure) -> Self {
        Self::AlterProcedure(statement)
    }

    #[cfg(test)]
    pub(crate) const fn as_alter_procedure(&self) -> Option<&AlterProcedure> {
        match self {
            Self::AlterProcedure(statement) => Some(statement),
            _ => None,
        }
    }

    fn event_trigger_change(change: EventTriggerChange) -> Self {
        Self::EventTriggerChange(Box::new(change))
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::SelectStatement(query) => query.visit(visitor),
            Self::InsertStatement(insert) => insert.visit(visitor),
            Self::UpdateStatement(update) => update.visit(visitor),
            Self::DeleteStatement(delete) => delete.visit(visitor),
            Self::MergeStatement(merge) => merge.visit(visitor),
            Self::CreateView(view) => view.visit_references(visitor),
            Self::CreateTableAs(table) => table.visit_references(visitor),
            Self::SqliteMaintenance(operation) => operation.visit_references(visitor),
            Self::AlterTable(table) => table.visit_references(visitor),
            Self::AlterView(view) => view.visit_references(visitor),
            Self::AlterOwner(owner) => owner.visit_references(visitor),
            Self::AlterFunction(statement) => statement.visit_references(visitor),
            Self::AlterProcedure(statement) => statement.visit_references(visitor),
            Self::CreateSequence(sequence) => sequence.visit_references(visitor),
            Self::AlterSequence(sequence) => sequence.visit_references(visitor),
            Self::DropRule(rule) => rule.visit_references(visitor),
            Self::DropTrigger(trigger) => trigger.visit_references(visitor),
            Self::RenameSchema(schema) => schema.visit_references(visitor),
            Self::CreateSchema(schema) => schema.visit_references(visitor),
            Self::CreateRule(rule) => rule.visit_references(visitor),
            Self::CreateTrigger(trigger) => trigger.visit_references(visitor),
            Self::CreateLanguage(_) => Ok(()),
            Self::EventTriggerChange(_) => Ok(()),
            Self::CreateEventTrigger(trigger) => trigger.visit_references(visitor),
            Self::CreateTable(table) => table.visit_references(visitor),
            Self::CreateCompType(composite) => composite.visit_references(visitor),
            Self::CreateIndex(index) => index.visit_references(visitor),
            Self::CreateFunction(function) => function.visit_references(visitor),
            Self::CreateOperator(operator) => operator.visit_references(visitor),
            Self::CreateTransform(transform) => transform.visit_references(visitor),
            Self::CreateCast(cast) => cast.visit_references(visitor),
            Self::AlterOperator(operator) => operator.visit_references(visitor),
            Self::CreateDomain(domain) => domain.visit_references(visitor),
            _ => Ok(()),
        }
    }
    pub(crate) fn walk_nested_command<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::SelectStatement(query) => query.walk(visitor),
            Self::InsertStatement(insert) => insert.walk(visitor),
            Self::MergeStatement(merge) => merge.walk(visitor),
            Self::UpdateStatement(update) => {
                update.target().walk_identity(visitor);
                update.walk(visitor)
            }
            Self::DeleteStatement(delete) => {
                delete.target().walk_identity(visitor);
                delete.walk(visitor)
            }
            _ => unreachable!("only resolved common query/DML actions are traversed here"),
        }
    }
    pub(crate) fn visit_nested_command<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::SelectStatement(query) => query.visit(visitor),
            Self::InsertStatement(insert) => insert.visit(visitor),
            Self::MergeStatement(merge) => merge.visit(visitor),
            Self::UpdateStatement(update) => {
                update.target().visit_identity(visitor);
                update.visit(visitor)
            }
            Self::DeleteStatement(delete) => {
                delete.target().visit_identity(visitor);
                delete.visit(visitor)
            }
            _ => unreachable!("only resolved common query/DML actions are traversed here"),
        }
    }

    /// Retain an analyzed rule definition.
    pub fn create_rule(rule: &CreateRule) -> Self {
        Self::CreateRule(Box::new(rule.clone()))
    }
    /// Inspect the statement-specific rule definition.
    pub fn rule(&self) -> Option<&CreateRule> {
        if let Self::CreateRule(rule) = self {
            Some(rule)
        } else {
            None
        }
    }
    pub(crate) const fn rule_returning(&self) -> Option<&ResultColumnCollection> {
        match self {
            Self::InsertStatement(statement) => Some(statement.result_columns()),
            Self::UpdateStatement(statement) => Some(statement.result_columns()),
            Self::DeleteStatement(statement) => Some(statement.result_columns()),
            _ => None,
        }
    }
    /// Retain a resolved trigger statement.
    pub fn create_trigger(trigger: &CreateTrigger) -> Self {
        Self::CreateTrigger(Box::new(trigger.clone()))
    }
    /// Inspect a resolved trigger statement.
    pub fn trigger(&self) -> Option<&CreateTrigger> {
        if let Self::CreateTrigger(trigger) = self {
            Some(trigger)
        } else {
            None
        }
    }
    /// Inspect an analyzed ALTER TABLE statement and its applicability.
    pub const fn alter_table_statement(&self) -> Option<&AlterTable> {
        if let Self::AlterTable(statement) = self {
            Some(statement)
        } else {
            None
        }
    }
    /// Inspect a resolved SELECT/query statement, including a rule action.
    pub const fn select_statement(&self) -> Option<&SelectStatement> {
        if let Self::SelectStatement(query) = self {
            Some(query)
        } else {
            None
        }
    }
    /// Ordered output columns for SELECT or DML RETURNING.
    #[must_use]
    pub fn result_columns(&self) -> Option<&ResultColumnCollection> {
        if let Some(merge) = self.as_merge() {
            return Some(merge.result_columns());
        }
        if let Some(columns) = self.query_result_columns() {
            Some(columns)
        } else {
            self.rule_returning()
        }
    }

    pub(crate) fn query_result_columns(&self) -> Option<&ResultColumnCollection> {
        if let Self::SelectStatement(query) = self {
            Some(query.result_columns())
        } else {
            None
        }
    }

    pub(crate) const fn unresolved_statement() -> Self {
        Self::UnresolvedStatement
    }
    pub(crate) fn user_mapping(change: UserMappingChange) -> Self {
        Self::UserMapping(Box::new(change))
    }
    pub(crate) fn create_foreign_server(server: CreateForeignServer) -> Self {
        Self::CreateForeignServer(Box::new(server))
    }
    pub(crate) fn create_table(table: &CreateTable) -> Self {
        Self::CreateTable(table.clone())
    }
    pub(crate) fn create_function(function: &CreateFunction) -> Self {
        Self::CreateFunction(function.clone())
    }
    pub(crate) fn create_schema(schema: &CreateSchema) -> Self {
        Self::CreateSchema(schema.clone())
    }
    pub(crate) fn create_domain(domain: &CreateDomain) -> Self {
        Self::CreateDomain(domain.clone())
    }
    pub(crate) fn create_table_as(table: &CreateTableAs) -> Self {
        Self::CreateTableAs(table.clone())
    }
    pub(crate) fn create_index(index: &CreateIndex) -> Self {
        Self::CreateIndex(index.clone())
    }
    pub(crate) fn alter_table(table: &AlterTable) -> Self {
        Self::AlterTable(table.clone())
    }
    pub(crate) fn alter_view(view: &AlterView) -> Self {
        Self::AlterView(view.clone())
    }
    pub(crate) fn alter_index(index: &AlterIndex) -> Self {
        Self::AlterIndex(Box::new(index.clone()))
    }
    /// Inspect the completed ALTER INDEX analysis.
    pub fn as_alter_index(&self) -> Option<&AlterIndex> {
        if let Self::AlterIndex(index) = self {
            Some(index)
        } else {
            None
        }
    }
    pub(crate) fn alter_sequence(sequence: &AlterSequence) -> Self {
        Self::AlterSequence(sequence.clone())
    }

    pub(crate) fn alter_foreign_table(change: AlterForeignTable) -> Self {
        Self::AlterForeignTable(Box::new(change))
    }

    pub(crate) fn apply_relation_alter<TContext: ParseContext>(
        &self,
        mut context: TContext,
    ) -> Result<TContext, AnalysisError> {
        match self {
            Self::UnresolvedStatement => Ok(context),
            Self::AlterTable(table) => match context.apply_alter_table(table) {
                Ok(_) | Err(AlterTableApplicationError::Rejected) => Ok(context),
                Err(AlterTableApplicationError::Fatal(error)) => Err(error),
            },
            Self::AlterForeignTable(change) => change.apply(context),
            Self::AlterView(view) => view.apply(context),
            Self::AlterSequence(sequence) => context.apply_alter_sequence(sequence),
            Self::AlterIndex(index) => context.apply_alter_index(index),
            Self::RenameType(rename) => {
                rename.apply(&mut context)?;
                Ok(context)
            }
            _ => AnalysisError::raise_unexpected_input("alter relation result"),
        }
    }

    pub(crate) fn merge(merge: &MergeStatement) -> Self {
        Self::MergeStatement(merge.clone())
    }
    /// Inspect an analyzed MERGE.
    pub const fn as_merge(&self) -> Option<&MergeStatement> {
        match self {
            Self::MergeStatement(merge) => Some(merge),
            _ => None,
        }
    }
    pub(crate) fn delete(delete: &DeleteStatement) -> Self {
        Self::DeleteStatement(delete.clone())
    }
    /// Inspect an analyzed DELETE.
    pub const fn as_delete(&self) -> Option<&DeleteStatement> {
        match self {
            Self::DeleteStatement(delete) => Some(delete),
            _ => None,
        }
    }
    pub(crate) fn update(update: &UpdateStatement) -> Self {
        Self::UpdateStatement(update.clone())
    }
    /// Inspect an analyzed UPDATE.
    pub const fn as_update(&self) -> Option<&UpdateStatement> {
        match self {
            Self::UpdateStatement(update) => Some(update),
            _ => None,
        }
    }
    pub(crate) fn insert(insert: &InsertStatement) -> Self {
        Self::InsertStatement(insert.clone())
    }

    /// Inspect an analyzed INSERT.
    pub const fn as_insert(&self) -> Option<&InsertStatement> {
        match self {
            Self::InsertStatement(insert) => Some(insert),
            _ => None,
        }
    }

    pub(crate) fn select(query: &SelectStatement) -> Self {
        Self::SelectStatement(query.clone())
    }

    /// unwrap node as `SelectStatement`
    #[must_use]
    pub fn into_select_statemtnt(self) -> Option<SelectStatement> {
        match self {
            Self::SelectStatement(select_statement) => Some(select_statement),
            _ => None,
        }
    }

    /// unwrap node as [`DropTable`]
    #[must_use]
    pub fn into_drop_table(self) -> Option<DropTable> {
        if let Self::DropTable(t) = self {
            Some(t)
        } else {
            None
        }
    }

    /// cast as [`DropTable`]
    pub const fn as_drop_table(&self) -> Option<&DropTable> {
        if let Self::DropTable(t) = self {
            Some(t)
        } else {
            None
        }
    }

    /// Inspect an analyzed DROP VIEW or DROP MATERIALIZED VIEW statement.
    #[must_use]
    pub const fn as_drop_view(&self) -> Option<&DropView> {
        if let Self::DropView(statement) | Self::DropMaterializedView(statement) = self {
            Some(statement)
        } else {
            None
        }
    }

    /// cast as [`CreateTable`]
    pub const fn as_create_table(&self) -> Option<&CreateTable> {
        if let Self::CreateTable(t) = self {
            Some(t)
        } else {
            None
        }
    }
}

/// Analyzed COMMENT statement.
#[derive(Debug, Clone)]
pub struct Comment {
    target: String,
    object_type: ObjectKind,
    comment: String,
}

impl Comment {
    /// comment target
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    /// get comment target object type
    #[must_use]
    pub const fn object_type(&self) -> &ObjectKind {
        &self.object_type
    }

    /// get a comment text
    #[must_use]
    pub fn comment(&self) -> &str {
        &self.comment
    }

    /// Create a `COMMENT` statement.
    #[must_use]
    pub fn new(target: &str, object_type: ObjectKind, comment: &str) -> Self {
        Self {
            target: target.to_owned(),
            object_type,
            comment: comment.to_owned(),
        }
    }
}

// Analysis owned by the semantic definitions in this module.

impl Comment {
    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstComment,
        context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        let target = ast
            .canonical_target()
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        let comment = Self::new(&target, ast.object_kind(), ast.text());
        let context = context.apply_comment(&comment)?;
        Ok(AstAndContextPair::new(
            SemAst::from_comment(&comment),
            context,
        ))
    }
}

/// problem like error, internal error for Analysis
#[derive(Debug, thiserror::Error)]
pub enum ProblemLikeError {
    /// invalid operator name
    #[error("invalid operator name {0:?}")]
    InvalidOperatorName(Vec<String>),
    /// Parser-accepted database qualification on an operator.
    #[error("cross-database operator reference {0:?}")]
    CrossDatabaseOperatorReference(Vec<String>),
}

impl ProblemLikeError {
    /// Create a diagnostic for an invalid operator name.
    pub const fn invalid_operator_name(value: Vec<String>) -> Self {
        Self::InvalidOperatorName(value)
    }

    pub(crate) fn cross_database_operator_reference(parts: &[String]) -> Self {
        Self::CrossDatabaseOperatorReference(parts.to_vec())
    }

    /// Convert this failure into its SQL analysis diagnostic.
    pub fn into_problem(self) -> AnalysisProblem {
        match self {
            Self::InvalidOperatorName(v) => AnalysisProblem::operator_name_syntax(&v),
            Self::CrossDatabaseOperatorReference(v) => {
                AnalysisProblem::cross_database_operator_reference(&v)
            }
        }
    }

    /// Report this failure through the supplied analysis context.
    pub fn report_problem_to<TContext>(self, context: &mut TContext) -> Result<(), AnalysisError>
    where
        TContext: ParseContext,
    {
        context.report_analysis_problem(self.into_problem())?;
        Ok(())
    }
}

/// Analyzed CREATE EXTENSION statement.
#[derive(Debug, Clone)]
pub struct CreateExtension {
    if_not_exists: bool,

    name: String,
    schema: Option<String>,
}

impl CreateExtension {
    /// Whether CREATE EXTENSION specified IF NOT EXISTS.
    #[must_use]
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    pub(crate) const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
    }

    pub(crate) fn from_name(name: &str) -> Self {
        Self {
            if_not_exists: false,
            name: name.to_owned(),
            schema: None,
        }
    }

    /// Explicit target schema, when specified.
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// get extension name
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

// Analysis owned by the semantic definitions in this module.

impl CreateExtension {
    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstExtension,
        context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        let mut extension = Self::from_name(ast.name()).with_if_not_exists(ast.if_not_exists());
        extension.schema = ast.schema().map(str::to_owned);
        let context = context.apply_create_extension(&extension)?;
        Ok(AstAndContextPair::new(
            SemAst::from_create_extension(&extension),
            context,
        ))
    }
}

/// Requested dependency behavior for a resolved DROP statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropDependencyBehavior {
    /// Remove dependent objects together with the explicitly selected object.
    Cascade,
    /// Reject removal if another object depends on the selected object.
    Restrict,
}
impl DropDependencyBehavior {
    /// CASCADE dependency behavior.
    pub const fn cascade() -> Self {
        Self::Cascade
    }
    /// RESTRICT dependency behavior, including PostgreSQL's omitted clause.
    pub const fn restrict() -> Self {
        Self::Restrict
    }
    /// Whether dependent objects are included in the requested removal.
    pub const fn is_cascade(self) -> bool {
        matches!(self, Self::Cascade)
    }
}

impl DropDependencyBehavior {
    pub(crate) const fn from_ast(ast: &DropBehavior) -> Self {
        match ast {
            DropBehavior::Cascade => Self::cascade(),
            DropBehavior::Restrict => Self::restrict(),
        }
    }
}

/// Resolved DROP RULE and the completed lookup outcome.
/// An IF EXISTS no-op retains the requested names and any resolved relation.
#[derive(Debug, Clone)]
pub struct DropRule {
    requested: FullName,
    requested_target: FullName,
    identity: Option<RuleIdentity>,
    found: bool,
    if_exists: bool,
    behavior: DropDependencyBehavior,
}
impl DropRule {
    fn visit_references<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(identity) = self.identity() {
            if let Some(id) = identity.view_id() {
                visitor.schema_view(id)?;
            } else if let Some(id) = identity.table_id() {
                visitor.schema_table(id)?;
            } else if let Some(target) = identity.target() {
                visitor.schema_relation_identity(target)?;
            }
        }
        Ok(())
    }

    pub(crate) fn new(
        requested: &FullName,
        requested_target: &FullName,
        identity: Option<&RuleIdentity>,
        found: bool,
        if_exists: bool,
        behavior: DropDependencyBehavior,
    ) -> Self {
        Self {
            requested: requested.clone(),
            requested_target: requested_target.clone(),
            identity: identity.cloned(),
            found,
            if_exists,
            behavior,
        }
    }
    /// Rule name supplied by the statement.
    pub const fn requested_name(&self) -> &FullName {
        &self.requested
    }
    /// ON relation name supplied by the statement.
    pub const fn requested_target(&self) -> &FullName {
        &self.requested_target
    }
    /// Relation-scoped identity, absent only if the ON relation was not found.
    pub const fn identity(&self) -> Option<&RuleIdentity> {
        self.identity.as_ref()
    }
    /// Whether the rule lookup found an effective definition.
    pub const fn found(&self) -> bool {
        self.found
    }
    /// Whether missing relations and rules are accepted as no-ops.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    /// Requested dependency behavior.
    pub const fn behavior(&self) -> DropDependencyBehavior {
        self.behavior
    }
    pub(crate) fn apply<C: ParseContext>(&self, mut context: C) -> Result<C, AnalysisError> {
        if !self.found {
            return Ok(context);
        }
        let identity = self
            .identity
            .as_ref()
            .expect("found rule has resolved identity");
        let source = context.get_source_path_with_span().cloned();
        identity.remove_rule(&mut context, source.as_ref());
        Ok(context)
    }
}

#[cfg(test)]
mod test_drop_masks_inherited_definition_and_recreation_replaces_the_tombstone {
    use crate::{
        context::{ParseContext, RuleInfoRead},
        test_helpers,
        test_helpers::heavy,
    };

    #[test]
    fn drop_masks_inherited_definition_and_recreation_replaces_the_tombstone()
    -> testresult::TestResult {
        let parent = heavy::catalog()?;
        let child = test_helpers::drop_rule_apply(
            test_helpers::drop_rule_layer(&parent),
            "DROP RULE audit ON item_view",
        )?
        .into_context()
        .freeze();
        assert!(child.rule(&test_helpers::identity()).is_none());
        assert!(
            test_helpers::drop_rule_layer(&child)
                .rule(&test_helpers::identity())
                .is_none()
        );
        assert!(parent.rule(&test_helpers::identity()).is_some());
        assert!(
            test_helpers::drop_rule_layer(&parent)
                .rule(&test_helpers::identity())
                .is_some()
        );
        assert_eq!(test_helpers::active_count(&parent), 2);
        assert_eq!(test_helpers::active_count(&child), 1);
        let grandchild = test_helpers::drop_rule_apply(
            test_helpers::drop_rule_layer(&child),
            test_helpers::CREATE_AUDIT,
        )?
        .into_context()
        .freeze();
        assert!(grandchild.rule(&test_helpers::identity()).is_some());
        assert_eq!(test_helpers::active_count(&grandchild), 2);
        assert!(child.rule(&test_helpers::identity()).is_none());
        Ok(())
    }
}
impl SemAst {
    /// Retain a resolved DROP RULE statement.
    pub fn drop_rule(statement: &DropRule) -> Self {
        Self::DropRule(statement.clone())
    }
    /// Inspect DROP RULE semantics and completed lookup outcome.
    pub const fn rule_drop(&self) -> Option<&DropRule> {
        if let Self::DropRule(statement) = self {
            Some(statement)
        } else {
            None
        }
    }
}
