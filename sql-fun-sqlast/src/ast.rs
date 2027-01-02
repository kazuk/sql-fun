//! Context-free SQL syntax shared by the parser frontends.
//!
//! Names in this module are spelling, not catalog bindings. In particular, type
//! names and function names do not imply that an object exists. Recursive edges
//! always stay in this representation, including expressions inside query clauses.
//! Converters consume newly built child nodes to avoid cloning recursive trees;
//! ordinary semantic factories borrow their inputs.

#![allow(dead_code)]

mod client_type;
mod conversion;

mod create_aggregate;
mod create_cast;
mod create_language;
mod create_operator;
mod create_operator_class;
mod create_transform;
mod create_type;
mod ddl;
mod default_privileges;
mod deparse;
mod do_statement;
mod document;
mod drop_behavior;
mod drop_cast;

mod event_trigger;
mod extension_membership;
mod foreign_data_wrapper;
mod foreign_server;
mod foreign_table;
mod mapping;
mod mutation;
mod notify;
mod operator_family;
mod option_declaration;
mod options;
mod postgres;
mod privileges;
mod projection;
mod public;
mod query_construction;
mod recursive_cte;
mod returning_options;
mod rows_from;
mod rule;
#[cfg(feature = "sqlite")]
mod sqlite;
mod tablespace;
mod traversal;
mod trigger;
mod user_mapping;
mod validation;

pub(crate) use self::{
    client_type::{ClientBuiltin, ClientTypeHint, ClientTypeName, ClientTypePath},
    conversion::CreateConversion,
    create_aggregate::{AggregateOption, AggregateOptionValue, CreateAggregate},
    create_cast::{CastContext, CastMethod, CreateCast},
    create_language::CreateLanguage,
    create_operator::{
        AlterOperator, CreateOperator, DropOperator, OperatorOption, OperatorOptionValue,
        OperatorSignature, valid_operator_token,
    },
    create_operator_class::{
        CreateOperatorClass, OperatorClassFunction, OperatorClassMember, OperatorClassOperator,
    },
    create_transform::CreateTransform,
    create_type::{AlterEnum, AlterTypeSettings, BaseTypeOption, CreateType},
    ddl::{
        AlterColumnType, AlterConstraintFlags, AlterDefinition, AlterOperation, CompositeField,
        CompositeType, Domain, Function, FunctionOption, FunctionParameter, GenericAction,
        GenericOption, Index, ParameterMode, PostgresAlterCommand, ReplicaIdentity, Schema,
        TableAs,
    },
    deparse::{SqlEmit, SqlWriter, render_full_name},
    document::{
        CmdType, JsonAggregate, JsonArgument, JsonArray, JsonArrayAggregate, JsonArrayQuery,
        JsonBehavior, JsonBehaviorType, JsonColumn, JsonEncoding, JsonExprOp, JsonFormat,
        JsonFormatType, JsonFunction, JsonKeyValue, JsonObject, JsonObjectAggregate, JsonOutput,
        JsonParse, JsonPath, JsonPredicate, JsonQuotes, JsonReturning, JsonScalar, JsonSerialize,
        JsonTable, JsonTableColumnType, JsonValue, JsonValueType, JsonWrapper, Merge,
        MergeMatchKind, MergeWhen, MultiAssignment, OverridingKind, Xml, XmlColumn, XmlExprOp,
        XmlOptionType, XmlSerialize, XmlTable,
    },
    drop_cast::DropCast,
    event_trigger::{Change, EventTrigger, EventTriggerFilter},
    extension_membership::ExtensionMembership,
    mapping::{Action, Mapping},
    notify::Notify,
    operator_family::{
        AlterOperatorFamily, AlterOperatorFamilyAction, CreateOperatorFamily,
        DropAccessMethodObject, OperatorFamilyDropMember, OperatorFamilyMemberKind,
    },
    option_declaration::{DeclarationOption, DeclarationOptionValue, OptionDeclaration},
    privileges::{
        ObjectPrivileges, PrivilegeAction, PrivilegeTarget, PrivilegeTargetKind, PrivilegeTargets,
        RoleMembership,
    },
    projection::{
        ProjectionError as ProjectionProjectionError, ProjectionReplacements, ProjectionScope,
        ProjectionScopes, ScopedSource, ScopedSourceEdit,
    },
    recursive_cte::cte_key,
    tablespace::{CreateTablespace, TablespaceAction, TablespaceOptions, TablespaceStatement},
    validation::ContainsInvalidCteClause,
};
pub use self::{
    create_type::{EnumChange, EnumPosition, EnumValueAddition, EnumValueRename},
    default_privileges::{
        DefaultPrivilegeOption, DefaultPrivileges, PrivilegeGrantee, PrivilegeObject,
        PrivilegeSpecification,
    },
    deparse::DeparseError,
    foreign_data_wrapper::{FdwRoutineClause, ForeignDataWrapper},
    foreign_server::ForeignServer,
    foreign_table::{
        FdwOption, ForeignTable, ForeignTableElement, ForeignTableElementKind, TableLike,
    },
    mutation::{AstMutationError, CteDefinition, HaveWithClause, WithClauseMut},
    options::{
        ConflictClause, CreateTableMode, Deferrability, Deferrable, ForeignKeyAction,
        ForeignKeyMatchType, GeneratedColumnMode, IdentityColumnMode, ObjectKind, Validity,
    },
    public::{CommonTableExpression, Statement, StatementKind, WithClause},
    user_mapping::{UserMapping, UserMappingOperation},
};
pub(crate) use crate::create_access_method::CreateAccessMethod;

use crate::{
    StringSpan,
    ast::projection::ProjectionError,
    names::ConstraintName,
    syn::{self, Opt, ScanToken},
};
use ::sql_fun_core::IVec;

// Syntax retention intentionally precedes semantic support for some SQL clauses.
// Construction tests cover these fields even when resolution does not consume them.

#[derive(Clone, Debug, Default, derive_getters::Getters)]
pub(crate) struct TableExtras {
    unlogged: bool,
    inherits: Vec<Name>,
    of_type: Option<TypeName>,
    on_commit: Option<CommitAction>,
    tablespace: Option<String>,
    access_method: Option<String>,
    partition_spec: Option<PartitionSpec>,
    partition_bound: Option<PartitionBound>,
}
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct PartitionSpec {
    strategy: String,
    keys: Vec<IndexExpression>,
}
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct PartitionBound {
    strategy: String,
    is_default: bool,
    modulus: i32,
    remainder: i32,
    list: Vec<Expr>,
    lower: Vec<PartitionDatum>,
    upper: Vec<PartitionDatum>,
}
#[derive(Clone, Debug)]
pub(crate) enum PartitionDatum {
    Min,
    Max,
    Value(Expr),
}
#[derive(Clone, Debug, Default, derive_getters::Getters)]
pub(crate) struct ConstraintExtras {
    #[getter(copy)]
    location: i32,
    #[getter(copy)]
    enforced: Option<bool>,

    #[getter(copy)]
    without_overlaps: bool,

    #[getter(copy)]
    fk_with_period: bool,

    #[getter(copy)]
    pk_with_period: bool,

    #[getter(copy)]
    deferrable: bool,

    #[getter(copy)]
    initially_deferred: bool,
    #[getter(copy)]
    skip_validation: bool,
    #[getter(copy)]
    no_inherit: bool,
    #[getter(skip)]
    nulls_not_distinct: bool,
    #[getter(skip)]
    include: Vec<String>,
    #[getter(skip)]
    options: Vec<SyntaxOption>,
    index_name: Option<String>,
    tablespace: Option<String>,
    #[getter(skip)]
    access_method: Option<String>,
    #[getter(skip)]
    predicate: Option<Expr>,
    #[getter(skip)]
    exclusions: Vec<ExclusionElement>,

    delete_columns: Vec<String>,
}
#[derive(Clone, Debug)]
pub(crate) struct ExclusionElement {
    expression: IndexExpression,
    operator: Name,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Table {
    extras: TableExtras,
    name: Name,
    columns: Vec<Column>,
    constraints: Vec<TableConstraint>,
    #[getter(copy)]
    temporary: bool,
    #[getter(copy)]
    mode: CreateTableMode,
    query: Option<Query>,
    options: Vec<SyntaxOption>,
}

impl Table {
    pub(crate) fn sqlite_column_is_exact_integer(&self, column: &str) -> bool {
        self.columns.iter().any(|definition| {
            definition.name.eq_ignore_ascii_case(column)
                && definition.type_name.as_ref().is_some_and(|ty| {
                    matches!(ty.name.parts(), [name] if name.eq_ignore_ascii_case("integer"))
                        && ty.sqlite_modifiers.is_none()
                        && ty.modifiers.is_empty()
                })
        })
    }
}

impl Table {
    pub(crate) fn access_method(&self) -> Option<&str> {
        self.extras.access_method.as_deref()
    }

    pub(crate) const fn is_partitioned(&self) -> bool {
        self.extras.partition_spec.is_some()
    }

    pub(crate) const fn is_partition(&self) -> bool {
        self.extras.partition_bound.is_some()
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Column {
    collation: Name,
    #[getter(skip)]
    compression: Option<String>,
    #[getter(skip)]
    storage: Option<String>,
    name: String,
    type_name: Option<TypeName>,
    #[getter(skip)]
    type_mod: Option<i32>,
    constraints: Vec<TableConstraint>,
    #[getter(copy)]
    not_null: Option<bool>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TableConstraint {
    extras: ConstraintExtras,
    name: Option<String>,
    keys: Vec<String>,
    constraint: ColumnConstraint,

    order: Vec<Order>,
    #[getter(skip)]
    auto_increment: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum ColumnConstraint {
    Enforcement(bool),
    Nullability(bool, Option<ConflictClause>, Option<Validity>),
    Default(Expr),
    Check(Expr),
    PrimaryKey(Option<ConflictClause>, Option<Deferrable>),
    Unique(Option<ConflictClause>),
    Identity(IdentityColumnMode),
    Generated(Expr, Option<GeneratedColumnMode>),
    ForeignKey(ForeignReference),
    Exclusion,
    Deferrability(bool),
    Deferred,
    Immediate,
    Collate(String),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct ForeignReference {
    table: Name,
    columns: Vec<String>,
    match_type: Option<ForeignKeyMatchType>,
    delete_action: Option<ForeignKeyAction>,
    update_action: Option<ForeignKeyAction>,
    deferrability: Option<Deferrability>,
    validity: Option<Validity>,
    ignored_matches: Vec<String>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct AlterRelation {
    name: Name,
    #[getter(copy)]
    kind: AlterRelationKind,
    commands: Vec<AlterCommand>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    only: bool,
}

impl AlterRelation {
    pub(crate) fn with_commands(&self, commands: Vec<AlterCommand>) -> Self {
        Self {
            commands,
            ..self.clone()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum AlterRelationKind {
    Table,
    ForeignTable,
    Index,
    CompositeType,
    Domain,
    View,
    MaterializedView,
    Sequence,
}

#[derive(Clone, Debug)]
pub(crate) enum AlterCommand {
    Postgres(Box<ddl::PostgresAlterCommand>),
    Owner(Role),
    Default(String, Expr),
    Constraint(TableConstraint),
    Cluster(String),
    Rename(Name),
    SetSchema(Name),
    ExtensionDependency(String, bool),
    MoveAllTablespace(Vec<Role>, String, bool),
    AddColumn(Column),
    AlterColumn(String, Column),
    RenameColumn(String, String),
    RenameConstraint(ConstraintName, ConstraintName),
    DropColumn(String),
    Unsupported(String),
}

impl AlterCommand {
    pub(crate) fn changes_owner(&self) -> bool {
        matches!(self, Self::Owner(_))
            || matches!(self, Self::Postgres(command) if matches!(command.operation(), ddl::AlterOperation::Owner))
    }
}

/// A context-free top-level SQL statement.
///
/// This is deliberately private while statement-family coverage is incomplete.
/// Parser frontends construct it without catalog access; semantic resolution is
/// performed only after construction has completed.
#[derive(Clone, Debug)]
pub(crate) enum StatementNode {
    Query(Query),
    Insert(Insert),
    Update(Update),
    Delete(Delete),
    Notify(Notify),
    Call(Box<Call>),
    Do(Box<do_statement::DoStatement>),
    Merge(Merge),
    View(View),
    DropRule(DropRule),
    AlterFunction(AlterFunction),
    AlterProcedure(AlterProcedure),
    DropFunction(DropFunction),
    DropProcedure(DropProcedure),
    CreateTrigger(CreateTrigger),
    CreateRule(CreateRule),
    DropTrigger(DropTrigger),
    Reindex(Option<Name>),
    OptimizeIndex(Option<Name>),
    Analyze(Option<Name>),
    Vacuum(Box<Vacuum>),
    Extension(Extension),
    ExtensionMembership(ExtensionMembership),
    VariableSet(VariableSet),
    EnumType(EnumType),
    CreateAggregate(Box<create_aggregate::CreateAggregate>),
    CreateOperator(CreateOperator),
    CreateTextSearchTemplate(option_declaration::OptionDeclaration),
    /// PostgreSQL text search parser declaration.
    CreateTextSearchParser(option_declaration::OptionDeclaration),
    CreateConversion(conversion::CreateConversion),
    CreateCollation(option_declaration::OptionDeclaration, bool),
    DropCollation(DropCollation),
    DropOperatorClass(Box<operator_family::DropAccessMethodObject>),
    DropOperatorFamily(Box<operator_family::DropAccessMethodObject>),
    AlterTextSearchConfiguration(Box<mapping::Mapping>),
    CreateTextSearchConfiguration(option_declaration::OptionDeclaration),
    CreateTextSearchDictionary(option_declaration::OptionDeclaration),
    AlterOperator(Box<AlterOperator>),
    DropOperator(DropOperator),
    CreateTransform(Box<create_transform::CreateTransform>),
    DropCast(Box<drop_cast::DropCast>),
    #[allow(dead_code, reason = "CREATE CAST interpretation is deferred to #1237")]
    CreateCast(Box<create_cast::CreateCast>),
    #[allow(
        dead_code,
        reason = "CREATE LANGUAGE interpretation is deferred to #1246"
    )]
    CreateLanguage(Box<create_language::CreateLanguage>),
    CreateAccessMethod(Box<CreateAccessMethod>),
    Tablespace(Box<TablespaceStatement>),
    CreateOperatorClass(Box<create_operator_class::CreateOperatorClass>),
    CreateOperatorFamily(Box<operator_family::CreateOperatorFamily>),
    AlterOperatorFamily(Box<operator_family::AlterOperatorFamily>),
    CreateType(CreateType),
    AlterTypeSettings(AlterTypeSettings),
    AlterEnum(AlterEnum),
    Sequence(Sequence),
    DropTable(DropTable),
    DropView(DropView),
    DropSequence(DropSequence),
    DropForeignDataWrapper(DropForeignDataWrapper),
    DropConversion(DropConversion),
    DropExtension(DropExtension),
    DropIndex(DropIndex),
    RenameSchema(RenameSchema),
    DropSchema(DropSchema),
    DropType(DropType),
    #[allow(
        dead_code,
        reason = "DROP MATERIALIZED VIEW interpretation is deferred to #1359"
    )]
    DropMaterializedView(DropMaterializedView),
    AlterSequence(AlterSequence),
    Comment(Comment),
    AlterOwner(AlterOwner),
    CompositeType(CompositeType),
    Domain(Domain),
    Function(Function),
    Schema(Schema),
    Index(Index),
    TableAs(TableAs),
    Table(Table),
    DefaultPrivileges(DefaultPrivileges),
    ObjectPrivileges(ObjectPrivileges),
    RoleMembership(RoleMembership),
    AlterEventTrigger(Change),
    DropEventTrigger(Change),
    CreateEventTrigger(EventTrigger),
    ForeignDataWrapper(ForeignDataWrapper),
    ForeignServer(ForeignServer),
    UserMapping(UserMapping),
    ForeignTable(ForeignTable),
    AlterRelation(AlterRelation),
}

impl StatementNode {
    const fn user_mapping(value: UserMapping) -> Self {
        Self::UserMapping(value)
    }

    const fn create_event_trigger(value: EventTrigger) -> Self {
        Self::CreateEventTrigger(value)
    }

    const fn create_conversion(value: conversion::CreateConversion) -> Self {
        Self::CreateConversion(value)
    }

    fn alter_text_search_configuration(value: mapping::Mapping) -> Self {
        Self::AlterTextSearchConfiguration(Box::new(value))
    }

    fn alter_operator(value: AlterOperator) -> Self {
        Self::AlterOperator(Box::new(value))
    }

    fn create_operator_class(value: create_operator_class::CreateOperatorClass) -> Self {
        Self::CreateOperatorClass(Box::new(value))
    }

    const fn alter_enum(value: AlterEnum) -> Self {
        Self::AlterEnum(value)
    }

    fn create_aggregate(value: create_aggregate::CreateAggregate) -> Self {
        Self::CreateAggregate(Box::new(value))
    }

    const fn create_operator(value: CreateOperator) -> Self {
        Self::CreateOperator(value)
    }

    const fn create_collation(
        value: option_declaration::OptionDeclaration,
        if_not_exists: bool,
    ) -> Self {
        Self::CreateCollation(value, if_not_exists)
    }

    const fn create_text_search_template(value: option_declaration::OptionDeclaration) -> Self {
        Self::CreateTextSearchTemplate(value)
    }

    const fn create_text_search_parser(value: option_declaration::OptionDeclaration) -> Self {
        Self::CreateTextSearchParser(value)
    }

    const fn create_text_search_configuration(
        value: option_declaration::OptionDeclaration,
    ) -> Self {
        Self::CreateTextSearchConfiguration(value)
    }

    const fn create_text_search_dictionary(value: option_declaration::OptionDeclaration) -> Self {
        Self::CreateTextSearchDictionary(value)
    }

    const fn drop_type(value: DropType) -> Self {
        Self::DropType(value)
    }

    const fn drop_collation(value: DropCollation) -> Self {
        Self::DropCollation(value)
    }

    const fn drop_sequence(value: DropSequence) -> Self {
        Self::DropSequence(value)
    }

    fn do_statement(value: do_statement::DoStatement) -> Self {
        Self::Do(Box::new(value))
    }

    const fn notify(value: Notify) -> Self {
        Self::Notify(value)
    }

    const fn object_privileges(value: ObjectPrivileges) -> Self {
        Self::ObjectPrivileges(value)
    }

    const fn role_membership(value: RoleMembership) -> Self {
        Self::RoleMembership(value)
    }

    const fn default_privileges(value: DefaultPrivileges) -> Self {
        Self::DefaultPrivileges(value)
    }
    const fn foreign_data_wrapper(value: ForeignDataWrapper) -> Self {
        Self::ForeignDataWrapper(value)
    }
    const fn foreign_server(value: ForeignServer) -> Self {
        Self::ForeignServer(value)
    }

    const fn foreign_table(value: ForeignTable) -> Self {
        Self::ForeignTable(value)
    }

    const fn query(value: Query) -> Self {
        Self::Query(value)
    }

    const fn insert(value: Insert) -> Self {
        Self::Insert(value)
    }

    const fn update(value: Update) -> Self {
        Self::Update(value)
    }

    const fn delete(value: Delete) -> Self {
        Self::Delete(value)
    }

    const fn merge(value: Merge) -> Self {
        Self::Merge(value)
    }

    const fn alter_event_trigger(value: Change) -> Self {
        Self::AlterEventTrigger(value)
    }
    const fn drop_event_trigger(value: Change) -> Self {
        Self::DropEventTrigger(value)
    }
    const fn create_trigger(value: CreateTrigger) -> Self {
        Self::CreateTrigger(value)
    }

    const fn create_rule(value: CreateRule) -> Self {
        Self::CreateRule(value)
    }

    const fn analyze(target: Option<Name>) -> Self {
        Self::Analyze(target)
    }

    fn vacuum(value: Vacuum) -> Self {
        Self::Vacuum(Box::new(value))
    }

    const fn drop_trigger(value: DropTrigger) -> Self {
        Self::DropTrigger(value)
    }

    const fn extension_membership(value: ExtensionMembership) -> Self {
        Self::ExtensionMembership(value)
    }

    const fn alter_procedure(value: AlterProcedure) -> Self {
        Self::AlterProcedure(value)
    }

    const fn alter_function(value: AlterFunction) -> Self {
        Self::AlterFunction(value)
    }

    const fn drop_procedure(value: DropProcedure) -> Self {
        Self::DropProcedure(value)
    }

    const fn drop_function(value: DropFunction) -> Self {
        Self::DropFunction(value)
    }

    const fn drop_rule(value: DropRule) -> Self {
        Self::DropRule(value)
    }

    const fn view(value: View) -> Self {
        Self::View(value)
    }

    fn drop_operator_class(value: operator_family::DropAccessMethodObject) -> Self {
        Self::DropOperatorClass(Box::new(value))
    }
    fn drop_operator_family(value: operator_family::DropAccessMethodObject) -> Self {
        Self::DropOperatorFamily(Box::new(value))
    }

    fn create_operator_family(value: operator_family::CreateOperatorFamily) -> Self {
        Self::CreateOperatorFamily(Box::new(value))
    }

    fn alter_operator_family(value: operator_family::AlterOperatorFamily) -> Self {
        Self::AlterOperatorFamily(Box::new(value))
    }

    fn create_language(value: create_language::CreateLanguage) -> Self {
        Self::CreateLanguage(Box::new(value))
    }

    fn create_cast(value: create_cast::CreateCast) -> Self {
        Self::CreateCast(Box::new(value))
    }

    fn create_access_method(value: CreateAccessMethod) -> Self {
        Self::CreateAccessMethod(Box::new(value))
    }

    const fn extension(value: Extension) -> Self {
        Self::Extension(value)
    }

    const fn variable_set(value: VariableSet) -> Self {
        Self::VariableSet(value)
    }

    const fn alter_type_settings(value: AlterTypeSettings) -> Self {
        Self::AlterTypeSettings(value)
    }

    const fn create_type(value: CreateType) -> Self {
        Self::CreateType(value)
    }

    const fn enum_type(value: EnumType) -> Self {
        Self::EnumType(value)
    }

    const fn sequence(value: Sequence) -> Self {
        Self::Sequence(value)
    }

    const fn drop_foreign_data_wrapper(value: DropForeignDataWrapper) -> Self {
        Self::DropForeignDataWrapper(value)
    }

    const fn drop_extension(value: DropExtension) -> Self {
        Self::DropExtension(value)
    }
    const fn drop_index(value: DropIndex) -> Self {
        Self::DropIndex(value)
    }

    const fn rename_schema(value: RenameSchema) -> Self {
        Self::RenameSchema(value)
    }

    const fn drop_schema(value: DropSchema) -> Self {
        Self::DropSchema(value)
    }

    const fn drop_table(value: DropTable) -> Self {
        Self::DropTable(value)
    }

    fn drop_cast(value: drop_cast::DropCast) -> Self {
        Self::DropCast(Box::new(value))
    }

    const fn drop_operator(value: DropOperator) -> Self {
        Self::DropOperator(value)
    }

    const fn drop_view(value: DropView) -> Self {
        Self::DropView(value)
    }

    const fn drop_materialized_view(value: DropMaterializedView) -> Self {
        Self::DropMaterializedView(value)
    }

    const fn alter_sequence(value: AlterSequence) -> Self {
        Self::AlterSequence(value)
    }

    const fn comment(value: Comment) -> Self {
        Self::Comment(value)
    }

    const fn alter_owner(value: AlterOwner) -> Self {
        Self::AlterOwner(value)
    }

    const fn composite_type(value: CompositeType) -> Self {
        Self::CompositeType(value)
    }

    const fn alter_relation(value: AlterRelation) -> Self {
        Self::AlterRelation(value)
    }

    const fn domain(value: Domain) -> Self {
        Self::Domain(value)
    }

    const fn function(value: Function) -> Self {
        Self::Function(value)
    }
    const fn schema(value: Schema) -> Self {
        Self::Schema(value)
    }
    const fn index(value: Index) -> Self {
        Self::Index(value)
    }
    const fn table_as(value: TableAs) -> Self {
        Self::TableAs(value)
    }

    const fn table(value: Table) -> Self {
        Self::Table(value)
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct AlterOwner {
    #[getter(copy)]
    object_kind: Option<ObjectKind>,
    relation: Option<Name>,
    object: Option<ObjectTarget>,
    owner: Role,
}

/// A named database object, optionally identified by its argument type list.
/// `None` distinguishes an unspecified signature from an explicitly empty `()`.
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct ObjectTarget {
    name: Vec<String>,
    argument_types: Option<Vec<ObjectArgument>>,
    #[getter(skip)]
    cast: Option<CastTarget>,
    type_name: Option<TypeName>,
    #[getter(skip)]
    domain_constraint: Option<DomainConstraintTarget>,
    #[getter(skip)]
    transform: Option<TransformTarget>,
}

#[derive(Clone, Debug)]
pub(crate) struct CastTarget {
    source: TypeName,
    target: TypeName,
}

#[derive(Clone, Debug)]
pub(crate) struct DomainConstraintTarget {
    domain: TypeName,
    constraint: String,
}

#[derive(Clone, Debug)]
pub(crate) struct TransformTarget {
    type_name: TypeName,
    language: String,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct ObjectArgument {
    #[getter(skip)]
    mode: Option<String>,
    #[getter(skip)]
    name: Option<String>,
    type_name: Option<TypeName>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Role {
    #[getter(copy)]
    kind: u32,
    name: String,
}

impl AlterOwner {
    const fn new(
        object_kind: Option<ObjectKind>,
        relation: Option<Name>,
        object: Option<ObjectTarget>,
        owner: Role,
    ) -> Self {
        Self {
            object_kind,
            relation,
            object,
            owner,
        }
    }
}

impl Role {
    fn new(kind: u32, name: &str) -> Self {
        Self {
            kind,
            name: name.to_owned(),
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Comment {
    #[getter(skip)]
    target: ObjectTarget,
    #[getter(copy)]
    object_kind: ObjectKind,
    text: String,
}

impl Comment {
    fn new(target: ObjectTarget, object_kind: ObjectKind, text: &str) -> Self {
        Self {
            target,
            object_kind,
            text: text.to_owned(),
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct AlterSequence {
    name: Name,
    options: Vec<SyntaxOption>,
    destination_schema: Option<Name>,
    #[getter(skip)]
    for_identity: bool,
    #[getter(skip)]
    missing_ok: bool,
}

impl AlterSequence {
    const fn new(
        name: Name,
        options: Vec<SyntaxOption>,
        for_identity: bool,
        missing_ok: bool,
    ) -> Self {
        Self {
            name,
            options,
            destination_schema: None,
            for_identity,
            missing_ok,
        }
    }

    fn set_schema(name: Name, destination: Name, missing_ok: bool) -> Self {
        let mut statement = Self::new(name, Vec::new(), false, missing_ok);
        statement.destination_schema = Some(destination);
        statement
    }

    pub(crate) const fn missing_ok(&self) -> bool {
        self.missing_ok
    }
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropIndex {
    names: Vec<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    concurrent: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropConversion {
    name: Name,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropForeignDataWrapper {
    names: Vec<String>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropExtension {
    names: Vec<String>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct RenameSchema {
    original: String,
    destination: String,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropSchema {
    names: Vec<String>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropCollation {
    targets: Vec<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropSequence {
    targets: Vec<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropType {
    targets: Vec<TypeName>,
    #[getter(copy)]
    domain: bool,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropView {
    targets: Vec<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct DropMaterializedView {
    targets: Vec<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DropTable {
    names: Vec<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    cascade: bool,
    #[getter(skip)]
    concurrent: bool,
}

impl DropTable {
    const fn new(names: Vec<Name>, if_exists: bool, cascade: bool, concurrent: bool) -> Self {
        Self {
            names,
            if_exists,
            cascade,
            concurrent,
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Sequence {
    #[getter(copy)]
    temporary: bool,
    name: Name,
    options: Vec<SyntaxOption>,
    #[getter(skip)]
    owner_id: u32,
    #[getter(skip)]
    for_identity: bool,
    #[getter(copy)]
    if_not_exists: bool,
}

impl Sequence {
    const fn with_temporary(mut self, value: bool) -> Self {
        self.temporary = value;
        self
    }
    const fn new(
        name: Name,
        options: Vec<SyntaxOption>,
        owner_id: u32,
        for_identity: bool,
        if_not_exists: bool,
    ) -> Self {
        Self {
            temporary: false,
            name,
            options,
            owner_id,
            for_identity,
            if_not_exists,
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct EnumType {
    name: Name,
    values: Vec<String>,
}

impl EnumType {
    const fn new(name: Name, values: Vec<String>) -> Self {
        Self { name, values }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct VariableSet {
    #[getter(copy)]
    kind: VariableSetKind,
    #[getter(copy)]
    is_local: bool,
    name: String,
    arguments: Vec<Expr>,
    #[getter(skip)]
    transaction_options: Option<Vec<SyntaxOption>>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum VariableSetKind {
    Value,
    Default,
    Current,
    Multi,
    Reset,
    ResetAll,
}

impl VariableSet {
    fn new(name: &str, arguments: Vec<Expr>) -> Self {
        Self {
            kind: VariableSetKind::Value,
            is_local: false,
            name: name.to_owned(),
            arguments,
            transaction_options: None,
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Extension {
    #[getter(copy)]
    if_not_exists: bool,
    #[getter(skip)]
    options: Vec<SyntaxOption>,
    name: String,
}

impl Extension {
    pub(crate) fn schema(&self) -> Option<&str> {
        self.options.iter().find_map(|option| {
            if option.namespace.is_none()
                && option.name == "schema"
                && let Some(SyntaxValue::Expression(Expr::Literal(Literal::String(name)))) =
                    &option.value
            {
                Some(name.as_str())
            } else {
                None
            }
        })
    }

    fn new(name: &str) -> Self {
        Self {
            if_not_exists: false,
            options: Vec::new(),
            name: name.to_owned(),
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct View {
    name: Name,
    aliases: Vec<String>,
    query: Query,
    #[getter(copy)]
    replace: bool,
    options: Vec<SyntaxOption>,
    #[getter(copy)]
    check_option: ViewCheckOption,
    #[getter(copy)]
    temporary: bool,
    #[getter(copy)]
    if_not_exists: bool,
    #[getter(copy)]
    materialized: bool,
}

impl View {
    #[expect(clippy::too_many_arguments)]
    const fn new(
        name: Name,
        aliases: Vec<String>,
        query: Query,
        replace: bool,
        options: Vec<SyntaxOption>,
        check_option: ViewCheckOption,
        temporary: bool,
        if_not_exists: bool,
        materialized: bool,
    ) -> Self {
        Self {
            name,
            aliases,
            query,
            replace,
            options,
            check_option,
            temporary,
            if_not_exists,
            materialized,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ViewCheckOption {
    None,
    Local,
    Cascaded,
}

pub(crate) trait TryFromWithTokens<T>
where
    Self: Sized,
{
    type Error;

    fn try_from_with_tokens(value: T, tokens: &IVec<ScanToken>) -> Result<Self, Self::Error>;
}

pub(crate) trait TryFromWithTokensOpt<T>
where
    Self: Sized,
{
    type Error;

    fn try_from_with_tokens_opt(
        value: T,
        tokens: &IVec<ScanToken>,
    ) -> Result<Option<Self>, Self::Error>;
}

pub(crate) trait TryFromOpt<T>: TryFrom<T> {
    fn try_from_opt(value: Option<T>) -> Result<Option<Self>, <Self as TryFrom<T>>::Error>
    where
        Self: Sized,
    {
        value.map(Self::try_from).transpose()
    }
}

impl<T, U> TryFromOpt<T> for U where U: TryFrom<T> {}

pub(crate) trait TryFromList<T>: Sized {
    type Error;

    fn try_from_list(values: &[T]) -> Result<Vec<Self>, Self::Error>;
}

impl<T, U, E> TryFromList<T> for U
where
    for<'a> U: TryFrom<&'a T, Error = E>,
{
    type Error = E;

    fn try_from_list(values: &[T]) -> Result<Vec<Self>, Self::Error> {
        values.iter().map(Self::try_from).collect()
    }
}

pub(crate) trait FromList<T>: Sized {
    fn from_list(values: &[T]) -> Vec<Self>;
}

impl<T, U> FromList<T> for U
where
    for<'a> U: From<&'a T>,
{
    fn from_list(values: &[T]) -> Vec<Self> {
        values.iter().map(Self::from).collect()
    }
}

pub(crate) trait FromOpt<T>: Sized {
    fn from_opt(value: Option<T>) -> Option<Self>;
}

impl<T, U> FromOpt<T> for U
where
    U: From<T>,
{
    fn from_opt(value: Option<T>) -> Option<Self> {
        value.map(Self::from)
    }
}

pub(crate) trait TryCollectFromWithTokens<T>
where
    Self: Sized,
{
    type Error;

    fn try_collect_from_with_tokens(
        nodes: T,
        tokens: &IVec<ScanToken>,
    ) -> Result<Vec<Self>, Self::Error>;
}

/// SQL dialect explicitly selected for parsing and AST editing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dialect {
    /// PostgreSQL SQL syntax.
    Postgres,
    /// SQLite SQL syntax; parsing requires the `sqlite` feature.
    Sqlite,
}

impl Dialect {
    /// Select PostgreSQL.
    pub const fn postgres() -> Self {
        Self::Postgres
    }
    /// Select SQLite.
    pub const fn sqlite() -> Self {
        Self::Sqlite
    }
}

impl std::fmt::Display for Dialect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Postgres => "PostgreSQL",
            Self::Sqlite => "SQLite",
        })
    }
}

impl From<&::sql_fun_core::SqlFunMetadata> for Dialect {
    fn from(metadata: &::sql_fun_core::SqlFunMetadata) -> Self {
        match metadata.sql_dialect() {
            ::sql_fun_core::SqlDialect::PostgreSQL => Self::postgres(),
            #[cfg(feature = "sqlite")]
            ::sql_fun_core::SqlDialect::SQLite => Self::sqlite(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Name(Vec<String>);

impl Name {
    pub(crate) fn parts(&self) -> &[String] {
        &self.0
    }

    pub(crate) fn from_parts(parts: &[String]) -> Self {
        Self(parts.to_vec())
    }

    pub(crate) fn local(value: &str) -> Self {
        Self(vec![value.to_owned()])
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TypeName {
    name: Name,
    modifiers: Vec<Expr>,
    array_bounds: Vec<Option<i32>>,
    #[getter(copy)]
    set_of: bool,
    #[getter(copy)]
    percent_type: bool,
    #[getter(skip)]
    sqlite_name_snapshot: Option<Name>,
    #[getter(skip)]
    sqlite_parts: Vec<SqliteTypeNamePart>,
    #[getter(skip)]
    sqlite_modifiers: Option<SqliteTypeModifiers>,
    #[getter(skip)]
    location: Option<StringSpan>,
}

#[derive(Clone, Debug)]
pub(crate) struct SqliteTypeNamePart {
    name: String,
    quote: Option<char>,
    leading_trivia: Vec<SqliteTypeNameTrivia>,
    trailing_trivia: Vec<SqliteTypeNameTrivia>,
}

#[derive(Clone, Debug)]
pub(crate) struct SqliteTypeModifiers {
    values: Vec<SqliteTypeModifier>,
    ast_spellings: Vec<String>,
    trailing_trivia: Vec<SqliteTypeNameTrivia>,
}

#[derive(Clone, Debug)]
pub(crate) struct SqliteTypeModifier {
    leading_trivia: Vec<SqliteTypeNameTrivia>,
    spelling: String,
    trailing_trivia: Vec<SqliteTypeNameTrivia>,
}

#[derive(Clone, Debug)]
pub(crate) enum SqliteTypeNameTrivia {
    Whitespace(String),
    BlockComment(String),
    LineComment(String),
}

#[derive(Clone, Debug)]
pub(crate) enum Literal {
    Null,
    Integer(i32),
    Numeric(String),
    String(String),
    Boolean(bool),
    BitString(String),
    Blob(String),
    Keyword(String),
}

impl Literal {
    fn valid_numeric(value: &str, is_postgres: bool) -> bool {
        let value = value.strip_prefix(['+', '-']).unwrap_or(value);
        if !is_postgres && (value.starts_with("0x") || value.starts_with("0X")) {
            return Self::digit_run(&value[2..], false, u8::is_ascii_hexdigit);
        }
        let decimal = |text: &str| Self::digit_run(text, is_postgres, u8::is_ascii_digit);
        let mantissa = if let Some((mantissa, exponent)) = value.split_once(['e', 'E']) {
            if !decimal(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)) {
                return false;
            }
            mantissa
        } else {
            value
        };
        if let Some((integer, fraction)) = mantissa.split_once('.') {
            (!integer.is_empty() || !fraction.is_empty())
                && (integer.is_empty() || decimal(integer))
                && (fraction.is_empty() || decimal(fraction))
        } else {
            decimal(mantissa)
        }
    }

    fn digit_run(text: &str, is_postgres: bool, is_digit: fn(&u8) -> bool) -> bool {
        if is_postgres {
            return !text.is_empty() && text.as_bytes().iter().all(is_digit);
        }
        // SQLite accepts underscores only between digits.
        text.split('_')
            .all(|part| !part.is_empty() && part.as_bytes().iter().all(is_digit))
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Vacuum {
    database: Option<Name>,
    destination: Option<Expr>,
}

#[derive(Clone, Debug)]
pub(crate) enum Expr {
    Literal(Literal),
    Column(Name),
    Star(Name),
    Parameter(Parameter),
    Operator(Box<OperatorExpr>),
    Boolean(Box<BooleanExpr>),
    NullTest(Box<NullTest>),
    TruthTest(Box<TruthTest>),
    Cast(Box<Cast>),
    Collate(Box<Collate>),
    Call(Box<Call>),
    Case(Box<Case>),
    Subquery(Box<Subquery>),
    Array(Vec<Self>),
    Row(Vec<Self>),
    List(Vec<Self>),
    Parenthesized(Vec<Self>),
    Indirection(Box<Indirection>),
    NamedArgument(Box<NamedArgument>),
    SqlValue(SqlValue),
    Default,
    Raise(Box<Raise>),
    InTable(Box<InTable>),
    Document(document::DocumentExpr),
    Grouping(Vec<Self>),
    CurrentOf(CurrentOf),
    MergeAction,
}

impl Literal {
    const fn null() -> Self {
        Self::Null
    }
}

impl Expr {
    fn sqlite_key_term(&self) -> Option<(&str, Option<&str>)> {
        match self {
            Self::Column(name) => match name.parts() {
                [column] => Some((column.as_str(), None)),
                _ => None,
            },
            Self::Literal(Literal::String(column)) => Some((column.as_str(), None)),
            Self::Parenthesized(expressions) => match expressions.as_slice() {
                [expression] => expression.sqlite_key_term(),
                _ => None,
            },
            Self::Collate(collate) => {
                let (column, _) = collate.argument().sqlite_key_term()?;
                Some((column, collate.name().parts().last().map(String::as_str)))
            }
            _ => None,
        }
    }
}

impl Expr {
    // The common AST retains the spelling of SQL value functions that share a
    // semantic variant. A cast or CASE with an ELSE can inherit that spelling.
    pub(crate) fn postgres_sql_value_projection_name(&self) -> Option<&str> {
        match self {
            Self::SqlValue(value) => Some(value.name()),
            Self::Cast(value) => value.argument().postgres_sql_value_projection_name(),
            Self::Case(value) => value
                .otherwise()
                .as_ref()?
                .postgres_sql_value_projection_name(),
            Self::Collate(value) => value.argument().postgres_sql_value_projection_name(),
            Self::Indirection(value) => value.argument().postgres_sql_value_projection_name(),
            _ => None,
        }
    }

    // The parser's cast type spelling can differ from the catalog identity,
    // for example when a cast uses the array type's catalog name _int4.
    pub(crate) fn postgres_weak_projection_name(&self) -> Option<&str> {
        match self {
            Self::Cast(value) => value.target().name().parts().last().map(String::as_str),
            Self::Case(_) => Some("case"),
            Self::Collate(value) => value.argument().postgres_weak_projection_name(),
            Self::Indirection(value) => value.argument().postgres_weak_projection_name(),
            _ => None,
        }
    }
}

impl Expr {
    pub(in crate::ast) const fn null() -> Self {
        Self::Literal(Literal::null())
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct CurrentOf {
    name: String,
    #[getter(copy)]
    parameter: i32,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Parameter {
    location: Option<StringSpan>,
    #[getter(copy)]
    position: u32,
    name: Option<String>,
    type_name: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct InTable {
    argument: Expr,
    negated: bool,
    table: Name,
    arguments: Vec<Expr>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct OperatorExpr {
    name: Name,
    #[getter(copy)]
    kind: OperatorKind,
    left: Option<Expr>,
    right: Option<Expr>,
    escape: Option<Expr>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum OperatorKind {
    Ordinary,
    Any,
    All,
    Distinct,
    NotDistinct,
    NullIf,
    In,
    NotIn,
    Like,
    NotLike,
    ILike,
    Similar,
    Between,
    NotBetween,
    BetweenSymmetric,
    NotBetweenSymmetric,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct BooleanExpr {
    #[getter(copy)]
    operator: BooleanOperator,
    arguments: Vec<Expr>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum BooleanOperator {
    And,
    Or,
    Not,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct NullTest {
    argument: Expr,
    #[getter(copy)]
    negated: bool,
    #[getter(skip)]
    row: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TruthTest {
    argument: Expr,
    #[getter(copy)]
    value: Option<bool>,
    #[getter(copy)]
    negated: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Cast {
    argument: Expr,
    target: TypeName,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Collate {
    argument: Expr,
    name: Name,
    location: Option<StringSpan>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Call {
    #[getter(skip)]
    sql_syntax: bool,
    #[getter(copy)]
    kind: CallKind,
    name: Name,
    arguments: Vec<Expr>,
    argument_locations: Vec<Option<StringSpan>>,
    #[getter(copy)]
    star: bool,
    #[getter(copy)]
    distinct: bool,
    #[getter(copy)]
    variadic: bool,
    #[getter(copy)]
    within_group: bool,
    within_order: Vec<Order>,
    order: Vec<Order>,
    filter: Option<Expr>,
    over: Option<Window>,
    location: Option<StringSpan>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CallKind {
    Ordinary,
    Coalesce,
    MinMax,
}

impl CallKind {
    const fn ordinary() -> Self {
        Self::Ordinary
    }
    fn special(name: &str) -> Self {
        if name == "coalesce" {
            Self::Coalesce
        } else {
            Self::MinMax
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Case {
    argument: Option<Expr>,
    arms: Vec<CaseArm>,
    otherwise: Option<Expr>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct CaseArm {
    condition: Expr,
    result: Expr,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Subquery {
    query: Query,
    #[getter(copy)]
    kind: SubqueryKind,
    test: Option<Expr>,
    operator: Name,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SubqueryKind {
    Scalar,
    Exists,
    Any,
    All,
    Row,
    Array,
    MultiExpression,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Indirection {
    argument: Expr,
    items: Vec<Access>,
}

#[derive(Clone, Debug)]
pub(crate) enum Access {
    Field(String),
    Star,
    Index(Expr),
    Slice(Slice),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Slice {
    lower: Option<Expr>,
    upper: Option<Expr>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct NamedArgument {
    name: String,
    argument: Expr,
    location: Option<StringSpan>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct SqlValue {
    name: String,
    #[getter(copy)]
    precision: Option<i32>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Raise {
    action: RaiseAction,
    message: Option<Expr>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RaiseAction {
    Rollback,
    Abort,
    Fail,
    Ignore,
    Replace,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Query {
    with: With,
    body: QueryBody,
    order: Vec<Order>,
    limit: Option<Expr>,
    offset: Option<Expr>,
    #[getter(copy)]
    with_ties: bool,
    locks: Vec<Lock>,
}

#[derive(Clone, Debug)]
pub(crate) enum QueryBody {
    Select(Box<Select>),
    Values(Vec<Vec<Expr>>),
    Set(Box<SetQuery>),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct SetQuery {
    #[getter(copy)]
    operation: SetOperation,
    #[getter(copy)]
    all: bool,
    left: Query,
    right: Query,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SetOperation {
    Union,
    Intersect,
    Except,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Select {
    into: Option<Into>,
    distinct: Option<Vec<Expr>>,
    targets: Vec<Target>,
    from: Vec<FromItem>,
    predicate: Option<Expr>,
    group: Vec<Grouping>,
    #[getter(copy)]
    group_distinct: bool,
    having: Option<Expr>,
    windows: Vec<Window>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Target {
    #[getter(copy)]
    implicit_alias: bool,
    #[getter(copy)]
    location: Option<usize>,
    expression: Expr,
    alias: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum Grouping {
    Expression(Expr),
    Empty,
    Rollup(Vec<Self>),
    Cube(Vec<Self>),
    Sets(Vec<Self>),
    Simple(Vec<Self>),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Order {
    expression: Expr,
    #[getter(copy)]
    descending: Option<bool>,
    #[getter(copy)]
    nulls_first: Option<bool>,
    using: Option<Name>,
}

#[derive(Clone, Debug, Default, derive_getters::Getters)]
pub(crate) struct With {
    #[getter(copy)]
    recursive: bool,
    entries: Vec<Cte>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Cte {
    name: String,
    #[getter(skip)]
    columns: Vec<CteColumn>,
    #[getter(copy)]
    materialized: Option<bool>,
    body: CteBody,
    search: Option<Search>,
    cycle: Option<Cycle>,
}

#[derive(Clone, Debug)]
pub(crate) struct CteColumn {
    name: String,
    collation: Option<String>,
    descending: Option<bool>,
}

impl Cte {
    pub(crate) const fn requires_recursive(&self) -> bool {
        self.search.is_some() || self.cycle.is_some()
    }

    pub(crate) fn column_names(&self) -> Vec<String> {
        self.columns
            .iter()
            .map(|column| column.name.clone())
            .collect()
    }
}

impl CteColumn {
    fn from_names(names: &[String]) -> Vec<Self> {
        let mut columns = Vec::new();
        for name in names {
            columns.push(Self {
                name: name.clone(),
                collation: None,
                descending: None,
            });
        }
        columns
    }
}

#[derive(Clone, Debug)]
pub(crate) enum CteBody {
    Query(Box<Query>),
    Insert(Box<Insert>),
    Update(Box<Update>),
    Delete(Box<Delete>),
    Merge(Box<Merge>),
}

impl CteBody {
    pub(crate) fn query(query: Query) -> Self {
        Self::Query(Box::new(query))
    }

    pub(crate) fn insert(insert: Insert) -> Self {
        Self::Insert(Box::new(insert))
    }

    pub(crate) fn update(update: Update) -> Self {
        Self::Update(Box::new(update))
    }

    pub(crate) fn delete(delete: Delete) -> Self {
        Self::Delete(Box::new(delete))
    }

    pub(crate) fn merge(merge: Merge) -> Self {
        Self::Merge(Box::new(merge))
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Search {
    columns: Vec<String>,
    #[getter(copy)]
    breadth_first: bool,
    sequence: String,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Cycle {
    columns: Vec<String>,
    mark: String,
    value: Option<Expr>,
    default: Option<Expr>,
    path: String,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Alias {
    name: String,
    columns: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum FromItem {
    Relation(Relation),
    Query(Box<DerivedTable>),
    Join(Box<Join>),
    Functions(TableFunctions),
    Group(Box<FromGroup>),
    Sample(Box<TableSample>),
    Xml(Box<XmlTable>),
    Json(Box<JsonTable>),
}

impl FromItem {
    pub(crate) const fn relation(relation: Relation) -> Self {
        Self::Relation(relation)
    }

    pub(crate) fn query(query: DerivedTable) -> Self {
        Self::Query(Box::new(query))
    }

    pub(crate) fn join(join: Join) -> Self {
        Self::Join(Box::new(join))
    }

    pub(crate) const fn functions(functions: TableFunctions) -> Self {
        Self::Functions(functions)
    }

    pub(crate) fn group(group: FromGroup) -> Self {
        Self::Group(Box::new(group))
    }

    pub(crate) fn sample(sample: TableSample) -> Self {
        Self::Sample(Box::new(sample))
    }

    pub(crate) fn xml(table: XmlTable) -> Self {
        Self::Xml(Box::new(table))
    }

    pub(crate) fn json(table: JsonTable) -> Self {
        Self::Json(Box::new(table))
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Relation {
    name: Name,
    alias: Option<Alias>,

    #[getter(copy)]
    inherit: bool,

    persistence: String,
    indexed: Option<String>,
    #[getter(copy)]
    not_indexed: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DerivedTable {
    query: Query,
    alias: Option<Alias>,
    #[getter(copy)]
    lateral: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct FromGroup {
    items: Vec<FromItem>,
    alias: Option<Alias>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Join {
    left: FromItem,
    right: FromItem,
    #[getter(copy)]
    kind: JoinKind,
    #[getter(copy)]
    natural: bool,
    condition: Option<Expr>,
    using: Vec<String>,
    using_alias: Option<Alias>,
    alias: Option<Alias>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
    Cross,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TableFunctions {
    calls: Vec<TableFunction>,
    alias: Option<Alias>,
    #[getter(skip)]
    lateral: bool,
    #[getter(copy)]
    ordinality: bool,
    #[getter(copy)]
    rows_from: bool,
    columns: Vec<TypedColumn>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TableFunction {
    expression: Expr,
    columns: Vec<TypedColumn>,
}

impl TableFunctions {
    pub(crate) fn single(call: TableFunction, alias: Option<Alias>) -> Self {
        Self {
            calls: vec![call],
            alias,
            lateral: false,
            ordinality: false,
            rows_from: false,
            columns: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TypedColumn {
    name: String,
    type_name: TypeName,
    collation: Option<Name>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TableSample {
    relation: FromItem,
    method: Name,
    arguments: Vec<Expr>,
    repeatable: Option<Expr>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Window {
    #[getter(copy)]
    reference_only: bool,
    name: Option<String>,
    reference: Option<String>,
    partition: Vec<Expr>,
    order: Vec<Order>,
    frame: Option<Frame>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Frame {
    #[getter(copy)]
    mode: FrameMode,
    start: FrameBound,
    end: Option<FrameBound>,
    #[getter(copy)]
    exclusion: Option<FrameExclusion>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum FrameMode {
    Rows,
    Range,
    Groups,
}

#[derive(Clone, Debug)]
pub(crate) enum FrameBound {
    UnboundedPreceding,
    Preceding(Expr),
    CurrentRow,
    Following(Expr),
    UnboundedFollowing,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum FrameExclusion {
    CurrentRow,
    Group,
    Ties,
    NoOthers,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Lock {
    relations: Vec<Name>,
    #[getter(copy)]
    strength: Option<LockStrength>,
    #[getter(copy)]
    wait: Option<LockWait>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Assignment {
    name: String,
    indirection: Vec<Access>,
    value: Option<Expr>,
}

#[derive(Clone, Debug)]
pub(crate) struct ReturningOption {
    old: bool,
    alias: String,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Insert {
    with: With,
    relation: Relation,
    columns: Vec<Assignment>,
    source: Option<Query>,
    #[getter(copy)]
    overriding: Option<OverridingKind>,
    conflict: Option<Conflict>,
    or_conflict: Option<ConflictClause>,
    returning: Vec<Target>,
    returning_options: Vec<ReturningOption>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Conflict {
    #[getter(copy)]
    action: Option<ConflictAction>,
    inference: Vec<IndexExpression>,
    inference_predicate: Option<Expr>,
    constraint: Option<String>,
    #[getter(skip)]
    assignments: Vec<Assignment>,
    #[getter(skip)]
    predicate: Option<Expr>,
    next: Option<Box<Self>>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct IndexExpression {
    name: Option<String>,
    alias: Option<String>,
    expression: Option<Expr>,
    collation: Name,
    operator_class: Name,
    options: Vec<SyntaxOption>,
    #[getter(copy)]
    descending: Option<bool>,
    #[getter(copy)]
    using_order: bool,
    #[getter(copy)]
    nulls_first: Option<bool>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Into {
    relation: Relation,

    columns: Vec<String>,
    access_method: Option<String>,
    #[getter(skip)]
    options: Vec<SyntaxOption>,
    #[getter(skip)]
    on_commit: Option<CommitAction>,
    tablespace: Option<String>,
    #[getter(skip)]
    skip_data: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct SyntaxOption {
    namespace: Option<String>,
    name: String,
    value: Option<SyntaxValue>,
}

#[derive(Clone, Debug)]
pub(crate) enum SyntaxValue {
    Expression(Expr),
    Type(TypeName),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Update {
    with: With,
    relation: Relation,
    assignments: Vec<Assignment>,
    from: Vec<FromItem>,
    predicate: Option<Expr>,
    returning: Vec<Target>,
    returning_options: Vec<ReturningOption>,
    or_conflict: Option<ConflictClause>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct Delete {
    with: With,
    relation: Relation,
    using: Vec<FromItem>,
    predicate: Option<Expr>,
    returning: Vec<Target>,
    returning_options: Vec<ReturningOption>,
}

#[cfg(test)]
impl Delete {
    pub(crate) fn set_current_of_parameter(&mut self, parameter: i32) {
        let Some(Expr::CurrentOf(cursor)) = &mut self.predicate else {
            panic!("CURRENT OF predicate required");
        };
        cursor.parameter = parameter;
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LockStrength {
    None,
    KeyShare,
    Share,
    NoKeyUpdate,
    Update,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LockWait {
    Block,
    Skip,
    Error,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ConflictAction {
    None,
    Nothing,
    Update,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CommitAction {
    None,
    PreserveRows,
    DeleteRows,
    Drop,
}

impl BooleanOperator {
    const fn and() -> Self {
        Self::And
    }
    const fn or() -> Self {
        Self::Or
    }
    const fn not() -> Self {
        Self::Not
    }
}

impl OperatorKind {
    const fn ordinary() -> Self {
        Self::Ordinary
    }
    const fn not_between() -> Self {
        Self::NotBetween
    }
    const fn between() -> Self {
        Self::Between
    }
    const fn not_in() -> Self {
        Self::NotIn
    }
    const fn in_list() -> Self {
        Self::In
    }
    const fn not_like() -> Self {
        Self::NotLike
    }
    const fn like() -> Self {
        Self::Like
    }
}

impl SubqueryKind {
    const fn scalar() -> Self {
        Self::Scalar
    }
    const fn exists() -> Self {
        Self::Exists
    }
    const fn any() -> Self {
        Self::Any
    }
}

// Unresolved PostgreSQL rule syntax; no catalog or writable-view assumptions.
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct CreateRule {
    name: Name,
    relation: Relation,
    #[getter(copy)]
    replace: bool,
    #[getter(copy)]
    event: RuleEvent,
    predicate: Option<Expr>,
    #[getter(copy)]
    instead: bool,
    actions: Vec<StatementNode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuleEvent {
    Select,
    Insert,
    Update,
    Delete,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct AlterProcedure {
    target: ObjectTarget,
    change: ProcedureChange,
}

#[derive(Clone, Debug)]
pub(crate) enum ProcedureChange {
    Attributes(Vec<ddl::FunctionOption>),
    Rename(String),
    SetSchema(String),
    AddDependency(String),
    RemoveDependency(String),
}

impl AlterProcedure {
    const fn new(target: ObjectTarget, change: ProcedureChange) -> Self {
        Self { target, change }
    }
}

impl ProcedureChange {
    const fn attributes(options: Vec<ddl::FunctionOption>) -> Self {
        Self::Attributes(options)
    }
    fn rename(name: &str) -> Self {
        Self::Rename(name.to_owned())
    }
    fn set_schema(name: &str) -> Self {
        Self::SetSchema(name.to_owned())
    }
    fn add_dependency(name: &str) -> Self {
        Self::AddDependency(name.to_owned())
    }
    fn remove_dependency(name: &str) -> Self {
        Self::RemoveDependency(name.to_owned())
    }
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct AlterFunction {
    rename: Option<String>,
    schema: Option<String>,
    target: ObjectTarget,
    options: Vec<ddl::FunctionOption>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DropFunction {
    targets: Vec<ObjectTarget>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DropProcedure {
    targets: Vec<ObjectTarget>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

impl DropProcedure {
    const fn new(targets: Vec<ObjectTarget>, if_exists: bool, behavior: DropBehavior) -> Self {
        Self {
            targets,
            if_exists,
            behavior,
        }
    }
}

// Unresolved PostgreSQL DROP RULE syntax; the ON relation is always explicit.
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DropRule {
    name: Name,
    relation: Name,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: DropBehavior,
}

// DROP TRIGGER retains only syntax; SQLite has no ON relation or drop behavior.
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DropTrigger {
    name: Name,
    relation: Option<Name>,
    #[getter(copy)]
    if_exists: bool,
    #[getter(copy)]
    behavior: Option<DropBehavior>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropBehavior {
    Cascade,
    Restrict,
}

// Unresolved trigger syntax; interpretation belongs to statement-specific analyzers.
#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct CreateTrigger {
    name: Name,
    relation: Relation,
    #[getter(copy)]
    replace: bool,
    #[getter(copy)]
    if_not_exists: bool,
    #[getter(copy)]
    temporary: bool,
    #[getter(copy)]
    timing: Option<TriggerTiming>,
    events: Vec<TriggerEvent>,
    #[getter(copy)]
    granularity: Option<TriggerGranularity>,
    predicate: Option<Expr>,
    constraint: Option<TriggerConstraint>,
    transitions: Vec<TriggerTransition>,
    body: TriggerBody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TriggerTiming {
    Before,
    After,
    InsteadOf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TriggerGranularity {
    Row,
    Statement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TriggerEvent {
    Insert,
    Update(Vec<String>),
    Delete,
    Truncate,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TriggerConstraint {
    relation: Option<Relation>,
    #[getter(copy)]
    deferrable: bool,
    #[getter(copy)]
    initially_deferred: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TriggerTransition {
    name: String,
    #[getter(skip)]
    new: bool,
    #[getter(copy)]
    table: bool,
}

impl TriggerTransition {
    pub(crate) const fn is_new(&self) -> bool {
        self.new
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TriggerBody {
    Function(TriggerFunction),
    Commands(Vec<StatementNode>),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TriggerFunction {
    name: Name,
    arguments: Vec<String>,
}

#[cfg(test)]
impl Query {
    pub(crate) fn test_rows_functions(self) -> TableFunctions {
        let QueryBody::Select(mut select) = self.body else {
            panic!("select");
        };
        let FromItem::Functions(source) = select.from.pop().unwrap() else {
            panic!("function");
        };
        source
    }

    pub(crate) fn test_projection_statement(source: FromItem) -> Statement {
        Statement::from_node(
            StatementNode::query(Self::projection(&[], &[source])),
            Dialect::postgres(),
            StringSpan::default(),
        )
    }
}

#[cfg(test)]
impl StatementNode {
    pub(crate) fn into_test_drop_rule(self) -> DropRule {
        match self {
            Self::DropRule(rule) => rule,
            _ => panic!("DROP RULE node"),
        }
    }
}

#[cfg(test)]
impl StatementNode {
    pub(crate) fn into_test_drop_trigger(self) -> DropTrigger {
        match self {
            Self::DropTrigger(trigger) => trigger,
            _ => panic!("DROP TRIGGER node"),
        }
    }
}

#[cfg(test)]
impl ColumnConstraint {
    pub(crate) const fn test_primary_key() -> Self {
        Self::PrimaryKey(None, None)
    }
}

impl TableConstraint {
    pub(crate) fn sqlite_key_terms(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.order
            .iter()
            .filter_map(|term| term.expression().sqlite_key_term())
    }
}

#[cfg(test)]
impl TableConstraint {
    pub(crate) fn test_new(
        name: Option<&str>,
        keys: &[&str],
        constraint: ColumnConstraint,
    ) -> Self {
        Self {
            extras: ConstraintExtras::default(),
            name: name.map(str::to_owned),
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            constraint,
            order: Vec::new(),
            auto_increment: false,
        }
    }

    pub(crate) const fn test_with_auto_increment(mut self) -> Self {
        self.auto_increment = true;
        self
    }
}

impl ConstraintExtras {
    // Attributes compared by PostgreSQL transformIndexConstraints for ordinary
    // PRIMARY KEY and UNIQUE declarations. Storage options do not distinguish them.
    pub(crate) fn same_key_attributes(&self, other: &Self) -> bool {
        self.include == other.include
            && self.nulls_not_distinct == other.nulls_not_distinct
            && self.access_method == other.access_method
            && self.without_overlaps == other.without_overlaps
    }

    pub(crate) fn identity_sequence_names(&self) -> impl Iterator<Item = &Name> {
        self.options.iter().filter_map(|option| match option {
            SyntaxOption {
                name,
                value: Some(SyntaxValue::Expression(Expr::Column(sequence))),
                ..
            } if name == "sequence_name" => Some(sequence),
            _ => None,
        })
    }

    pub(crate) fn explicit_enforcement(
        value: &syn::Constraint,
        tokens: &IVec<syn::ScanToken>,
    ) -> Option<bool> {
        if !matches!(
            value.get_contype().as_inner(),
            Some(syn::ConstrType::ConstrCheck | syn::ConstrType::ConstrForeign)
        ) {
            return None;
        }
        let mut depth = 0;
        for token in tokens
            .iter()
            .filter(|token| token.get_start() >= value.get_location())
        {
            match token.get_token().as_inner() {
                Some(syn::Token::Ascii40) => depth += 1,
                Some(syn::Token::Ascii41) if depth == 0 => break,
                Some(syn::Token::Ascii41) => depth -= 1,
                Some(syn::Token::Ascii44) if depth == 0 => break,
                Some(syn::Token::Enforced) if depth == 0 => return Some(value.get_is_enforced()),
                _ => {}
            }
        }
        None
    }
}

impl ObjectTarget {
    pub(crate) fn has_modeless_signature(&self) -> bool {
        self.argument_types
            .as_ref()
            .is_some_and(|args| args.iter().all(|arg| !arg.has_mode()))
    }
}

impl ObjectArgument {
    pub(crate) const fn is_type_only(&self) -> bool {
        self.mode.is_none() && self.name.is_none()
    }

    const fn has_mode(&self) -> bool {
        self.mode.is_some()
    }

    pub(crate) fn is_output_only(&self) -> bool {
        self.mode.as_deref() == Some("OUT") || self.mode.as_deref() == Some("TABLE")
    }
}

// Location synchronization for syntax-only projection edits.

/// A rejected synchronization of syntax projection locations.
/// The destination statement remains unchanged on failure.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct TargetLocationError(TargetLocationProblem);

#[derive(Debug, thiserror::Error)]
enum TargetLocationProblem {
    #[error("wildcard location was not found")]
    NotFound,
    #[error("wildcard location is ambiguous")]
    Ambiguous,
    #[error("{0}")]
    InvalidExpression(String),
}

impl TargetLocationError {
    pub(crate) fn invalid(message: &str) -> Self {
        Self(TargetLocationProblem::invalid(message))
    }
    /// Whether the parser output has a target without a lexical location.
    pub const fn is_not_found(&self) -> bool {
        self.0.is_not_found()
    }
    /// Whether multiple parser targets share a lexical location.
    pub const fn is_ambiguous(&self) -> bool {
        self.0.is_ambiguous()
    }
    /// Whether the statements cannot be rendered or matched for synchronization.
    pub const fn is_invalid_expression(&self) -> bool {
        self.0.is_invalid_expression()
    }
}

impl TargetLocationProblem {
    const fn not_found() -> Self {
        Self::NotFound
    }
    const fn ambiguous() -> Self {
        Self::Ambiguous
    }
    fn invalid(message: &str) -> Self {
        Self::InvalidExpression(message.to_owned())
    }
    const fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound)
    }
    const fn is_ambiguous(&self) -> bool {
        matches!(self, Self::Ambiguous)
    }
    const fn is_invalid_expression(&self) -> bool {
        matches!(self, Self::InvalidExpression(_))
    }
}

impl From<ProjectionError> for TargetLocationError {
    fn from(error: ProjectionError) -> Self {
        if error.is_missing() {
            Self(TargetLocationProblem::not_found())
        } else if error.is_ambiguous() {
            Self(TargetLocationProblem::ambiguous())
        } else {
            Self::invalid("target collections differ after the parser round trip")
        }
    }
}

impl FromItem {
    pub(crate) fn clear_projection_alias(&mut self) {
        match self {
            Self::Join(node) => node.clear_projection_alias(),
            Self::Group(node) => node.clear_projection_alias(),
            _ => {}
        }
    }
}
impl Join {
    fn clear_projection_alias(&mut self) {
        self.alias = None;
    }
}
impl FromGroup {
    fn clear_projection_alias(&mut self) {
        self.alias = None;
    }
}
