mod cast_info;
mod conflict_info;

use crate::context::CollationCatalog;
#[cfg(test)]
use crate::context::ExtensionCatalog;
#[cfg(test)]
use crate::context::LargeObjectCatalog;
#[cfg(test)]
use crate::context::OperatorCatalog;
#[cfg(test)]
use crate::context::OperatorFamilyCatalog;
#[cfg(test)]
use crate::context::RoutineCatalog;
#[cfg(test)]
use crate::context::search_schemas;

use crate::{
    catalog_objects::{CollationId, Language, LargeObject, Schema, UserMapping},
    context::{
        CollationBinding, DeletedCatalogBinding, EventTriggerBinding, ExtensionBinding,
        ForeignDataWrapperBinding, FrozenCatalogAccess, FrozenPendingSqliteForeignKeys,
        InternalTriggerIdentity, LanguageBinding, NamedCatalogKind, OperatorClassBinding,
        OperatorFamilyBinding, OperatorRecord, OperatorSignatureVisitor, RoutineCandidates,
        RoutineDeletion, RoutineEntry, RoutineKey, RuleBinding, RuleId, TransformBinding,
        TransformId, TriggerBinding, TriggerId, TypeId, resolve_relation_name,
        table_dependency_targets, type_creation_location,
    },
    sem::{
        ActivationMode, AlterFunction, AlterOperator, AlterProcedure, CreateCast, CreateOperator,
        DefaultConversionKey, DropCast, DropFunction, DropOperator, DropProcedure,
        LanguageDefinition, ObjectPrivilegeChange, ObjectPrivilegeDeclaration, OperatorLinks,
        PartitionIndexPlan, RoleMembershipDeclaration, ViewDropCause,
    },
};

use crate::{
    catalog_objects::EventTriggerId,
    context::OperatorIdentities,
    sem::{OperatorClassId, OperatorId},
};

use crate::{
    AstAndContextPair, StringSpan,
    ast::{CreateTableMode, Dialect, ObjectKind, QueryBody},
    catalog_objects::{
        AccessMethod, Cast, Conversion, EventTrigger, ForeignDataWrapper, ForeignServer,
        ForeignTable, Function, Index, Operator, OperatorClass,
        OperatorFamily as CatalogOperatorFamily, Role as CatalogRole, Rule, Sequence, Table,
        Tablespace, TablespaceId, TextSearchConfiguration, TextSearchDictionary, TextSearchParser,
        TextSearchTemplate, Transform, Trigger, Type, View,
    },
    context::{
        AlterTableApplication, AlterTableApplicationError, BaseParseContext, ConfigurationCatalog,
        ConflictMasters, CursorBindings, DependentRule, DependentTrigger, DiagnosticContext,
        DictionaryCatalog, EventTriggerCatalog, ExtensionDefinition, ExtensionId,
        ForeignDataWrapperId, ForeignServerBinding, ForeignServerId, ForeignTableBinding,
        ForeignTableInfoRead, FrozenBaseContext, FunctionInfoRead, FunctionInfoWrite,
        GetSourcePathWithSpanOpt, IndexInfoRead, MappingCatalog, MutSourcePathWithSpan,
        OperatorInfoRead, OperatorRegistration, OwnershipCatalog, ParameterTypeHints, ParseContext,
        ParserCatalog, RoutineId, RuleCatalog, SchemaMember, SearchPathRead, SequenceInfoRead,
        SequenceInfoWrite, ServerCatalog, SourceAccessService, TableInfoRead, TableInfoWrite,
        TextSearchParserDeletion, TextSearchTemplateDeletion, TransformCatalog,
        TransformationInfoWrite, TriggerCatalog, TriggerInventoryMember, TriggerInventoryScope,
        TypeId, TypeInfoRead, TypeInfoWrite, ViewInfoRead, ViewInfoWrite, WrapperCatalog,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyLayer,
            DependencyRegistration,
        },
    },
    names::{FullName, OperatorName, SchemaName, TableName, ValidOperatorName},
    sem::{
        AccessMethodDefinition, AlterIndex, AlterOwner, AlterSequence, AlterTable, AlterView,
        AnalysisError, AnalysisProblem, AnalysisState, BinaryOperatorDefinition, CastContext,
        CatalogNameLookup, CollationDefinition, ColumnDefinition, Comment, ConversionId,
        CreateCompositeType, CreateDomain, CreateEnum, CreateExtension, CreateForeignDataWrapper,
        CreateFunction, CreateIndex, CreateRule, CreateSchema, CreateSequence, CreateTable,
        CreateTableAs, CreateTrigger, CreateView, CursorInfo, DataSource, DropCollation,
        DropExtension, DropForeignDataWrapper, DropIndex, DropOperatorClass, DropOperatorFamily, DropSchema, DropSequence,
        DropTable, DropType, DropView, EventTriggerChange, EventTriggerDefinition,
        ExtensionMembershipChange, ForeignActions, ForeignServerDefinition, ForeignTableDefinition,
        ForeignTableId, FromClause, FunctionOverloadCollection, FunctionParam, IndexId,
        InsertArbiter, InsertInferenceModifiers, Kind, OperatorClassDefinition, OperatorDefinition,
        OperatorFamily, OperatorFamilyId, OperatorFamilyKey, OperatorIdentity, OperatorKind,
        OverloadVariant, OwnedObjectDefinition, OwnershipIdentity, ParameterConstraints,
        RenameSchema, Role, RuleEvent, RuleIdentity, SamplingMethodLookup, SemAst, SemScalarExpr,
        SequenceId, SourcePathWithSpan, TableAlterRequest, TableId, TablespaceChange,
        TextSearchConfigurationDefinition, TextSearchConfigurationId,
        TextSearchDictionaryDefinition, TextSearchDictionaryId, TextSearchParserDefinition,
        TextSearchParserId, TextSearchTemplateDefinition, TextSearchTemplateId,
        TransformDefinition, TransformIdentity, TriggerIdentity, TypeDefinition, TypeReference,
        UserMappingIdentity, VariableSet, ViewDeleteSupport, ViewId, ViewInsertSupport,
        ViewMergeSupport, ViewUpdateSupport, WithClause, expand_search_path_inst,
        model_definitions,
    },
    test_helpers::{ast_query, source_span},
};

#[cfg(feature = "sqlite")]
use crate::sem::IndexElementCollection;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// ParseContext implementation for tests
#[derive(Clone, Debug, Default)]
pub struct TestContext<Constraints> {
    lint_configuration: ::sql_fun_core::LintConfigurations,
    rules: RuleCatalog,
    dependencies: DependencyLayer,
    ownership: OwnershipCatalog,
    transforms: TransformCatalog,
    extension_memberships: HashMap<OwnershipIdentity, Vec<ExtensionMembershipChange>>,
    access_methods: HashMap<String, AccessMethod>,
    text_search_templates: HashMap<FullName, TextSearchTemplate>,
    text_search_parsers: ParserCatalog,
    text_search_configurations: ConfigurationCatalog,
    text_search_dictionaries: DictionaryCatalog,
    event_triggers: EventTriggerCatalog,
    foreign_data_wrappers: WrapperCatalog,
    foreign_tables: HashMap<FullName, ForeignTable>,
    foreign_servers: ServerCatalog,
    user_mappings: MappingCatalog,
    triggers: TriggerCatalog,
    activation_triggers: HashMap<FullName, Vec<TriggerInventoryMember>>,
    partition_trigger_clones: HashMap<TriggerIdentity, Vec<TriggerIdentity>>,
    masters: Option<ConflictMasters>,
    function_set_properties: HashMap<(FullName, OverloadVariant), bool>,
    sampling_methods: Option<HashMap<FullName, SamplingMethodLookup>>,
    collation_results: HashMap<FullName, CatalogNameLookup>,
    operator_class_results: HashMap<(FullName, String), CatalogNameLookup>,
    expected_conflict_target: Option<TableName>,
    expected_conflict_modifiers: Option<Vec<InsertInferenceModifiers>>,
    conflict_arbiters: Vec<InsertArbiter>,
    metadata: Option<::sql_fun_core::SqlFunMetadata>,
    cast_declarations: HashMap<TypeReference, HashMap<TypeReference, Cast>>,
    operator_op_results: HashMap<(OperatorName, OperatorKind), Option<Operator>>,
    operator_ids: OperatorIdentities,
    search_path: Vec<SchemaName>,
    type_definitions: HashMap<FullName, Type>,
    forbid_type_enumeration: bool,
    ordered_types: HashSet<FullName>,
    array_elements: HashMap<TypeReference, TypeReference>,
    table_definitions: HashMap<FullName, Option<Table>>,
    view_definitions: HashMap<FullName, Option<View>>,
    view_delete_support: HashMap<FullName, ViewDeleteSupport>,
    view_update_support: HashMap<FullName, ViewUpdateSupport>,
    view_insert_support: HashMap<FullName, ViewInsertSupport>,
    view_merge_support: HashMap<FullName, ViewMergeSupport>,
    function_definitions: HashMap<FullName, FunctionOverloadCollection>,
    aggregate_functions: HashSet<FullName>,
    sequence_definitions: HashMap<FullName, Sequence>,
    function_row_properties: HashMap<(FullName, OverloadVariant), bool>,
    alter_tables: Vec<AlterTable>,
    drop_tables: Vec<DropTable>,
    create_indexes: Vec<Index>,
    sqlite_attachments: Vec<SchemaName>,
    turso_custom_method_indexes: HashSet<FullName>,
    turso_backing_indexes: HashSet<FullName>,
    turso_locale_collations: HashSet<FullName>,
    index_collations: HashSet<FullName>,
    problems: Vec<AnalysisProblem>,
    cursors: CursorBindings,
    analysis_state: AnalysisState,
    parameter_constraints: Constraints,
    parameter_type_hints: ParameterTypeHints,
    report_failure_after: Option<usize>,
    source: Option<SourcePathWithSpan>,
    table_ref_types: Vec<TableName>,
}

/// Mutable test analysis context, with query-local constraint results.
pub type TestParseContext = TestContext<ParameterConstraints>;

/// get [TestParseContext]
#[rstest::fixture]
pub fn test_context() -> TestParseContext {
    TestParseContext::default()
}

impl TestParseContext {
    fn register_owned(
        &mut self,
        owner: DependencyIdentity,
        dependent: DependencyIdentity,
        kind: DependencyKind,
        action: Arc<dyn CatalogDependent>,
    ) {
        self.clear_owned(&dependent);
        let mut edges = self.dependencies.get(&owner).unwrap_or(&[]).to_vec();
        edges.push(DependencyRegistration::new(dependent.clone(), kind, action));
        self.dependencies.replace(owner.clone(), edges);
        self.dependencies.replace_sources(dependent, vec![owner]);
    }

    fn clear_owned(&mut self, dependent: &DependencyIdentity) {
        for owner in self.dependencies.sources(dependent).unwrap_or(&[]).to_vec() {
            let mut edges = self.dependencies.get(&owner).unwrap_or(&[]).to_vec();
            edges.retain(|edge| edge.dependent() != dependent);
            self.dependencies.replace(owner, edges);
        }
        self.dependencies
            .replace_sources(dependent.clone(), Vec::new());
    }

    pub(crate) fn setup_activation_triggers(
        &mut self,
        relation: &FullName,
        triggers: &[TriggerInventoryMember],
    ) {
        self.activation_triggers
            .insert(relation.clone(), triggers.to_vec());
    }

    pub(crate) fn setup_partition_trigger_clones(
        &mut self,
        identity: &TriggerIdentity,
        clones: &[TriggerIdentity],
    ) {
        self.partition_trigger_clones
            .insert(identity.clone(), clones.to_vec());
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn setup_sqlite_attachment(&mut self, database: SchemaName) {
        self.sqlite_attachments.push(database);
    }

    pub(crate) fn setup_ordered_type(&mut self, name: &FullName) {
        self.ordered_types.insert(name.clone());
    }

    pub(crate) fn set_function_returns_set(
        &mut self,
        name: &FullName,
        overload: &OverloadVariant,
        returns_set: bool,
    ) {
        self.function_set_properties
            .insert((name.clone(), overload.clone()), returns_set);
    }

    pub(crate) fn set_sampling_method(&mut self, name: &FullName, method: &SamplingMethodLookup) {
        self.sampling_methods
            .get_or_insert_default()
            .insert(name.clone(), method.clone());
    }

    /// Select this fixture's analysis environment explicitly.
    pub(crate) fn with_dialect(mut self, dialect: Dialect) -> Self {
        let selected = if dialect == Dialect::sqlite() {
            "SQLite"
        } else {
            "postgres"
        };
        self.metadata = Some(
            ::serde_json::from_value(::serde_json::json!({
                "engine": selected, "dialect": selected, "version": "17", "search_path": ["public"]
            }))
            .expect("explicit fixture environment"),
        );
        self
    }

    /// Select a PostgreSQL target without loading a builtin catalog.
    pub(crate) fn with_postgres_version(mut self, version: &str) -> Self {
        self.metadata = Some(
            ::serde_json::from_value(::serde_json::json!({
                "engine": "postgres", "dialect": "postgres", "version": version,
                "search_path": ["public"]
            }))
            .unwrap(),
        );
        self
    }

    pub(crate) fn with_metadata(mut self, metadata: &::sql_fun_core::SqlFunMetadata) -> Self {
        self.metadata = Some(metadata.clone());
        self
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn with_index_maintenance_engine(
        mut self,
        engine: &str,
    ) -> Result<Self, serde_json::Error> {
        use crate::context::SearchPathWrite;

        self.metadata = Some(serde_json::from_value(serde_json::json!({
            "engine": engine, "dialect": "SQLite"
        }))?);
        self.set_search_path(&[SchemaName::from("main")]);
        Ok(self)
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn with_maintenance_index(self, index: &str) -> Result<Self, AnalysisError> {
        use crate::context::IndexInfoWrite;

        self.apply_create_index(&CreateIndex::new(
            &FullName::with_schema("main", index),
            &TableName::from(FullName::with_schema("main", "t")),
            &IndexElementCollection::default(),
        ))
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn setup_maintenance_table(&mut self, name: &FullName) {
        let definition = CreateTable::new(
            &TableName::from(name.clone()),
            Vec::new(),
            CreateTableMode::Default,
            false,
            &source_span(),
        );
        self.set_get_table_impl_result(name, &Some(definition));
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn setup_turso_method_index(&mut self, name: &FullName, backing: bool) {
        self.turso_custom_method_indexes.insert(name.clone());
        if backing {
            self.turso_backing_indexes.insert(name.clone());
        }
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn setup_turso_locale(&mut self, name: &FullName, referenced: bool) {
        self.turso_locale_collations.insert(name.clone());
        if referenced {
            self.index_collations.insert(name.clone());
        }
    }

    pub(crate) fn reject_diagnostics_after(&mut self, count: usize) {
        self.report_failure_after = Some(count);
    }

    pub(crate) fn forbid_type_enumeration(&mut self) {
        self.forbid_type_enumeration = true;
    }

    pub(crate) fn has_reported_problem(&self, code: &str) -> bool {
        self.problems.iter().any(|problem| problem.code() == code)
    }
    pub(crate) fn reported_problems(&self) -> &[AnalysisProblem] {
        &self.problems
    }
    /// setup [SearchPathRead::get_search_path] result
    pub fn set_get_search_path_result(&mut self, search_path: &[SchemaName]) {
        self.search_path = search_path.to_owned()
    }

    /// setup [TypeInfoRead::get_type_impl] result
    pub fn set_get_type_impl_result(
        &mut self,
        type_name: &FullName,
        type_definition: &TypeDefinition,
    ) {
        self.type_definitions
            .insert(type_name.clone(), Type::new(type_definition, None));
    }

    pub(crate) fn set_array_element(&mut self, array: &TypeReference, element: &TypeReference) {
        self.array_elements.insert(array.clone(), element.clone());
    }

    /// setup type for TypeReference
    pub fn setup_type(&mut self, type_ref: TypeReference) {
        let type_name = type_ref.full_name().expect("nominal type identity");
        let type_definition = TypeDefinition::builtin(type_name, None);
        self.set_get_type_impl_result(type_name, &type_definition);

        let cast_definition = Some(Cast::new(CastContext::NoConversion));
        self.set_get_implicit_cast_result(&type_ref, &type_ref, cast_definition);
    }
}

impl<Constraints: std::fmt::Debug> GetSourcePathWithSpanOpt for TestContext<Constraints> {
    fn get_source_path_with_span(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
}

impl MutSourcePathWithSpan for TestParseContext {
    fn set_source_path_with_span(&mut self, value: &SourcePathWithSpan) {
        self.source = Some(value.clone())
    }
}

impl<Constraints: std::fmt::Debug> SearchPathRead for TestContext<Constraints> {
    fn search_path_dialect(&self) -> Dialect {
        Dialect::from(BaseParseContext::metadata(self))
    }

    fn get_search_path(&self) -> &[SchemaName] {
        self.search_path.as_slice()
    }

    fn get_default_schema(&self) -> Option<SchemaName> {
        self.search_path.first().cloned()
    }
}

impl TestParseContext {
    /// setup [ViewInfoRead::get_view_impl] result
    pub fn set_get_view_impl_result(
        &mut self,
        view_name: &FullName,
        view_definition: &Option<View>,
    ) {
        self.view_definitions
            .insert(view_name.clone(), view_definition.clone());
    }
}

impl<Constraints: std::fmt::Debug> ViewInfoRead for TestContext<Constraints> {
    fn deleted_view(&self, _name: &FullName) -> Option<(&View, &ViewDropCause)> {
        None
    }

    fn get_view_by_id(&self, id: ViewId) -> Option<(&FullName, &View)> {
        self.view_definitions.iter().find_map(|(name, view)| {
            let view = view.as_ref()?;
            if view.id() == id {
                Some((name, view))
            } else {
                None
            }
        })
    }

    fn get_view_impl(&self, key: &FullName) -> Option<&View> {
        if let Some(v) = self.view_definitions.get(key) {
            v.as_ref()
        } else {
            None
        }
    }
}

impl ViewInfoWrite for TestParseContext {
    fn apply_drop_view(self, _statement: &DropView) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_alter_view(self, _alter_table: &AlterView) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_create_view(self, _create_view: &CreateView) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_select_rule_to_view(self, _rule: &CreateRule) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_create_table_as(
        self,
        _create_table_as: &CreateTableAs,
        _tablespace: TablespaceId,
    ) -> Result<Self, AnalysisError> {
        todo!()
    }
}

impl TestParseContext {
    /// setup [TableInfoRead::get_table_impl] result
    pub fn set_get_table_impl_result(
        &mut self,
        table_name: &FullName,
        table_definition: &Option<CreateTable>,
    ) {
        self.table_definitions.insert(
            table_name.clone(),
            table_definition
                .as_ref()
                .map(|dto| Table::from_create_table(dto, self)),
        );
    }

    /// setup [TableInfoRead::get_table_impl] result
    pub fn setup_table(
        &mut self,
        table_name: &str,
        columns: &[ColumnDefinition],
        source_span: &SourcePathWithSpan,
    ) {
        let table_full_name = FullName::with_schema("public", table_name);
        let table_definition = CreateTable::new(
            &TableName::from(table_full_name.clone()),
            columns.to_vec(),
            CreateTableMode::Default,
            false,
            source_span,
        );
        self.set_get_table_impl_result(&table_full_name, &Some(table_definition));
    }

    /// get applied create index length
    pub fn create_indexes_len(&self) -> usize {
        self.create_indexes.len()
    }

    /// get last applied create index
    pub fn last_create_index(&self) -> Option<&Index> {
        self.create_indexes.last()
    }
}

impl<Constraints: std::fmt::Debug> TableInfoRead for TestContext<Constraints> {
    fn table_dependency_targets(&self, id: TableId) -> Option<Vec<DependencyIdentity>> {
        table_dependency_targets(self, id)
    }

    fn inheritance_children(&self, _parent: &DependencyIdentity) -> &[DependencyIdentity] {
        &[]
    }

    fn partition_children(&self, _parent: &DependencyIdentity) -> &[DependencyIdentity] {
        &[]
    }

    fn constraint_bindings(&self, _key: &FullName) -> Option<&std::collections::HashSet<TableId>> {
        None
    }

    fn frozen_pending_sqlite_foreign_keys(
        &self,
        _access: FrozenCatalogAccess,
        _name: &FullName,
    ) -> Option<FrozenPendingSqliteForeignKeys<'_>> {
        None
    }

    fn get_table_by_id(&self, id: TableId) -> Option<(&FullName, &Table)> {
        self.table_definitions
            .iter()
            .find_map(|(name, definition)| {
                let definition = definition.as_ref()?;
                if definition.id() == id {
                    Some((name, definition))
                } else {
                    None
                }
            })
    }

    fn get_table_impl(&self, key: &FullName) -> Option<&Table> {
        if let Some(v) = self.table_definitions.get(key) {
            v.as_ref()
        } else {
            None
        }
    }
}

impl TableInfoWrite for TestParseContext {
    fn register_created_table_dependencies(
        &mut self,
        _name: &FullName,
        _table: &Table,
        _partition_indexes: &PartitionIndexPlan,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }

    fn execute_table_alter(&mut self, _: TableAlterRequest<'_>) -> Result<SemAst, AnalysisError> {
        AnalysisError::raise_unexpected_input("ALTER TABLE requires a SchemaFileContext fixture")
    }

    fn apply_alter_table(
        &mut self,
        alter_table: &AlterTable,
    ) -> Result<AlterTableApplication, AlterTableApplicationError> {
        alter_table.validate_analysis()?;
        if alter_table.is_no_op() {
            return Ok(AlterTableApplication::NoOp);
        }
        self.alter_tables.push(alter_table.clone());
        Ok(AlterTableApplication::Applied)
    }

    fn apply_drop_table(mut self, drop_table: &DropTable) -> Result<Self, AnalysisError> {
        self.drop_tables.push(drop_table.clone());
        Ok(self)
    }

    fn insert_create_table(&mut self, table_name: &FullName, create_table: &Table) {
        self.table_definitions
            .insert(table_name.clone(), Some(create_table.clone()));
    }
}

impl<Constraints: std::fmt::Debug> TypeInfoRead for TestContext<Constraints> {
    fn type_creation_location(&self, name: &FullName) -> Option<&SourcePathWithSpan> {
        type_creation_location(self, name)
    }

    fn type_id_impl(&self, _name: &FullName) -> Option<TypeId> {
        None
    }

    fn type_declaration_impl(&self, _id: TypeId) -> Option<(&FullName, &Type)> {
        None
    }

    fn generated_array_name_impl(&self, _element: TypeId) -> Option<&FullName> {
        None
    }

    fn local_type_references(&self) -> Vec<TypeReference> {
        Vec::new()
    }

    fn array_type_by_catalog_name(&self, _key: &FullName) -> Option<TypeReference> {
        None
    }

    fn builtin_array_catalog_name(&self, _element: &FullName) -> Option<FullName> {
        None
    }

    fn frozen_type_entry(&self, _access: FrozenCatalogAccess, _name: &FullName) -> Option<&Type> {
        None
    }

    fn type_references(&self) -> Vec<TypeReference> {
        assert!(
            !self.forbid_type_enumeration,
            "catalog-wide type enumeration is forbidden in this scenario"
        );
        self.type_definitions
            .keys()
            .map(|name| TypeReference::concrete_type_ref(name, false))
            .collect()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        if self.ordered_types.contains(name) {
            Some(true)
        } else {
            None
        }
    }

    fn get_type_impl(&self, key: &FullName) -> Option<&Type> {
        self.type_definitions.get(key)
    }

    fn get_array_item_type(&self, type_name: &TypeReference) -> Option<TypeReference> {
        if let Some(element) = self.array_elements.get(type_name) {
            return Some(element.clone());
        }
        if type_name.is_array() == Some(true) {
            Some(type_name.element_type())
        } else {
            None
        }
    }
}

impl<Constraints: std::fmt::Debug> SequenceInfoRead for TestContext<Constraints> {
    fn sequences_owned_by_table(&self, _id: TableId) -> Vec<Sequence> {
        Vec::new()
    }

    fn sequences_owned_by(&self, _table: &TableName) -> Vec<Sequence> {
        Vec::new()
    }

    fn get_sequence_by_id(&self, id: SequenceId) -> Option<(&FullName, &Sequence)> {
        self.sequence_definitions
            .iter()
            .find(|(_, sequence)| sequence.id() == id)
    }

    fn get_sequence_impl(&self, key: &FullName) -> Option<&Sequence> {
        self.sequence_definitions.get(key)
    }
}

impl TestParseContext {
    /// setup [OperatorInfoRead::get_operator_op] result
    pub fn set_get_operator_op_result(
        &mut self,
        operator_name: &OperatorName,
        has_left: bool,
        has_right: bool,
        result: Option<&OperatorDefinition>,
    ) {
        let kind = OperatorKind::from_operands(has_left, has_right).unwrap();
        let result = result.map(Operator::from_definition);
        // Test catalogs model builtin declarations in pg_catalog. Keep the supplied
        // key as well for exact-read mocks and SQLite's local operator namespace.
        if let Some(name) = operator_name.full_name() {
            let name = if name.schema().is_some() {
                name
            } else {
                name.replace_schema(&SchemaName::from("pg_catalog"))
            };
            let name = OperatorName::from_full_name(&name);
            if let Some(group) = &result {
                group.visit_operands(|left, right| {
                    if let Some(right) = right {
                        self.operator_ids
                            .insert(OperatorIdentity::bound(&name, left, right));
                    }
                });
            }
            self.operator_op_results
                .insert((name, kind), result.clone());
        }
        self.operator_op_results
            .insert((operator_name.clone(), kind), result);
    }

    /// setup [OperatorInfoRead::get_operator_op] result
    pub fn setup_binary(
        &mut self,
        name: &str,
        left_type: &str,
        right_type: &str,
        ret_type: &str,
        strict: bool,
    ) {
        let name = OperatorName::Valid(ValidOperatorName::new(name));
        let binary = BinaryOperatorDefinition::new(
            &TypeReference::from_master_type_name(left_type),
            &TypeReference::from_master_type_name(right_type),
            &TypeReference::from_master_type_name(ret_type),
            strict,
        );
        let op_def = OperatorDefinition::Binary(vec![binary]);
        self.set_get_operator_op_result(&name, true, true, Some(&op_def));
    }
}

impl<Constraints: std::fmt::Debug> OperatorInfoRead for TestContext<Constraints> {
    fn operator_is_system_required(&self, _identity: &OperatorIdentity) -> bool {
        false
    }

    fn operator_links(&self, _identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        None
    }

    fn operator_result_is_not_null(&self, _name: &OperatorName) -> Option<bool> {
        None
    }

    #[cfg(test)]
    fn test_operators(&self, _access: FrozenCatalogAccess) -> Option<&OperatorCatalog> {
        None
    }

    fn frozen_operator_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&OperatorRecord> {
        None
    }

    fn frozen_deleted_operator_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorRecord>> {
        None
    }

    fn frozen_operator_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: OperatorId,
    ) -> Option<&String> {
        None
    }

    fn frozen_operator_shells(
        &self,
        _access: FrozenCatalogAccess,
        _name: &OperatorName,
    ) -> &[OperatorIdentity] {
        &[]
    }

    fn local_operators(&self, _visit: &mut OperatorSignatureVisitor<'_>) {}

    fn operator_id(&self, identity: &OperatorIdentity) -> Option<OperatorId> {
        if identity.exists_in(|bound| self.get_operator_op(bound.name(), bound.kind())) {
            self.operator_ids.id(identity)
        } else {
            None
        }
    }

    fn operator_by_id(&self, id: OperatorId) -> Option<OperatorIdentity> {
        let identity = self.operator_ids.signature(id)?;
        if self.operator_id(&identity) == Some(id) {
            Some(identity)
        } else {
            None
        }
    }
    fn get_operator_op(&self, name: &OperatorName, kind: OperatorKind) -> Option<&Operator> {
        self.operator_op_results
            .get(&(name.clone(), kind))?
            .as_ref()
    }
}

impl<Constraints: std::fmt::Debug> FunctionInfoRead for TestContext<Constraints> {
    fn lookup_sampling_method(&self, name: &FullName) -> SamplingMethodLookup {
        let Some(methods) = &self.sampling_methods else {
            return SamplingMethodLookup::unavailable();
        };
        expand_search_path_inst(self, name, |key| methods.get(key).cloned())
            .unwrap_or_else(SamplingMethodLookup::not_found)
    }

    #[cfg(test)]
    fn test_routines(&self, _access: FrozenCatalogAccess) -> Option<&RoutineCatalog> {
        None
    }

    fn frozen_routine_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &RoutineKey,
    ) -> Option<&RoutineEntry> {
        None
    }

    fn frozen_deleted_routine_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &RoutineKey,
    ) -> Option<(&RoutineEntry, &RoutineDeletion)> {
        None
    }

    fn frozen_routine_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: RoutineId,
    ) -> Option<&RoutineKey> {
        None
    }

    fn has_frozen_routine_binding(&self, _access: FrozenCatalogAccess, _key: &RoutineKey) -> bool {
        false
    }

    fn frozen_routine_candidates(
        &self,
        _access: FrozenCatalogAccess,
        _name: &FullName,
    ) -> Option<RoutineCandidates<'_>> {
        None
    }

    fn local_routines(&self, _visit: &mut dyn FnMut(&FullName, &Function)) {}

    fn is_aggregate_impl(&self, name: &FullName) -> bool {
        self.aggregate_functions.contains(name)
    }
    fn function_returns_set(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        self.function_set_properties
            .get(&(name.clone(), overload.clone()))
            .copied()
            .expect("explicit mock returns_set metadata")
    }
    fn function_preserves_view_rows(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        if let Some(preserves_rows) = self
            .function_row_properties
            .get(&(name.clone(), overload.clone()))
        {
            return *preserves_rows;
        }
        todo!("mock function-kind properties")
    }

    fn get_function_impl(&self, name: &FullName) -> Option<FunctionOverloadCollection> {
        self.function_definitions.get(name).cloned()
    }
}

impl<Constraints: std::fmt::Debug> IndexInfoRead for TestContext<Constraints> {
    fn indexes_for_view(&self, _view: ViewId) -> Vec<&Index> {
        Vec::new()
    }

    fn sqlite_maintenance_index(&self, name: &FullName) -> Option<FullName> {
        let lookup = |key: &FullName| {
            self.create_indexes
                .iter()
                .find(|index| index.name().sqlite_eq(key))
                .map(|index| index.name().clone())
        };
        if name.schema().is_some() {
            return lookup(name);
        }
        search_schemas(self, true)
            .into_iter()
            .find_map(|schema| lookup(&name.replace_schema(&schema)))
    }

    fn index_uses_collation(&self, collation: &FullName) -> bool {
        self.index_collations.contains(collation)
    }

    fn index_has_custom_method(&self, name: &FullName) -> bool {
        self.turso_custom_method_indexes.contains(name)
    }

    fn index_is_backing_btree(&self, name: &FullName) -> bool {
        self.turso_backing_indexes.contains(name)
    }

    fn indexes_for_table_id(&self, id: TableId) -> Vec<&Index> {
        self.create_indexes
            .iter()
            .filter(|index| index.target().table_id() == Some(id))
            .collect()
    }
    fn indexes_for_relation(&self, relation: &FullName) -> Vec<&Index> {
        self.create_indexes
            .iter()
            .filter(|index| {
                index.target().name_with_catalog_lookup(
                    |id| self.get_table_by_id(id).map(|(name, _)| name),
                    |id| self.get_view_by_id(id).map(|(name, _)| name),
                ) == Some(relation)
            })
            .collect()
    }
    fn index_name_by_id(&self, id: IndexId) -> Option<&FullName> {
        self.get_index_by_id(id).map(Index::name)
    }

    fn get_index_by_id(&self, id: IndexId) -> Option<&Index> {
        let index = self.create_indexes.iter().find(|index| index.id() == id)?;
        self.get_index_impl(index.name())
            .filter(|current| current.id() == id)
    }
    fn get_index_impl(&self, index_name: &FullName) -> Option<&Index> {
        self.create_indexes
            .iter()
            .rev()
            .find(|index| index.name() == index_name)
    }
}

impl DiagnosticContext for TestParseContext {
    #[track_caller]
    fn report_problem(&mut self, problem: AnalysisProblem) -> Result<(), AnalysisError> {
        if self.report_failure_after == Some(self.problems.len()) {
            return Err(std::io::Error::other("diagnostic sink rejected a problem").into());
        }
        self.problems.push(problem);
        Ok(())
    }
}

impl<Constraints> crate::context::OperatorFamilyInfoRead for TestContext<Constraints> {
    fn operator_class_defaults(
        &self,
        _method: &str,
        _input: &TypeReference,
    ) -> Vec<&OperatorClass> {
        Vec::new()
    }

    fn operator_family_classes(&self, _key: &OperatorFamilyKey) -> Vec<&OperatorClass> {
        Vec::new()
    }

    fn operator_class_for_family_type(
        &self,
        _key: &OperatorFamilyKey,
        _typ: &TypeReference,
    ) -> Option<&OperatorClass> {
        None
    }

    fn has_default_operator_class(&self, _method: &str, _typ: &TypeReference) -> bool {
        false
    }

    fn operator_family(&self, _key: &OperatorFamilyKey) -> Option<&CatalogOperatorFamily> {
        None
    }

    #[cfg(test)]
    fn test_operator_families(
        &self,
        _access: FrozenCatalogAccess,
    ) -> Option<&OperatorFamilyCatalog> {
        None
    }

    fn frozen_operator_family_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&OperatorFamilyBinding> {
        None
    }

    fn frozen_deleted_operator_family_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorFamilyBinding>> {
        None
    }

    fn frozen_operator_family_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: OperatorFamilyId,
    ) -> Option<&String> {
        None
    }

    fn master_operator_class(&self, name: &FullName, method: &str) -> Option<&OperatorClass> {
        self.masters.as_ref()?.operator_class(name, method)
    }

    fn operator_class_id(&self, name: &FullName, method: &str) -> Option<OperatorClassId> {
        self.masters.as_ref()?.operator_class(name, method)?.id()
    }

    fn operator_class_by_id(&self, id: OperatorClassId) -> Option<&OperatorClass> {
        self.masters.as_ref()?.operator_class_by_id(id)
    }

    fn operator_family_id(&self, _key: &OperatorFamilyKey) -> Option<OperatorFamilyId> {
        None
    }
    fn operator_family_by_id(&self, _id: OperatorFamilyId) -> Option<&CatalogOperatorFamily> {
        None
    }

    fn operator_registrations(&self, _: &OperatorIdentity) -> Vec<OperatorRegistration<'_>> {
        Vec::new()
    }
}

impl crate::context::OperatorFamilyInfoWrite for TestParseContext {
    fn apply_drop_operator_family(self, _: &DropOperatorFamily) -> Result<Self, AnalysisError> {
        Ok(self)
    }

    fn publish_operator_class(
        self,
        _class: &OperatorClassDefinition,
        _family: &OperatorFamily,
    ) -> Self {
        self
    }

    fn publish_operator_family(self, _family: &OperatorFamily) -> Self {
        self
    }
}

impl<Constraints> crate::context::AccessMethodInfoRead for TestContext<Constraints> {
    fn access_method_can_exclude(&self, _name: &str) -> Option<bool> {
        None
    }

    fn frozen_deleted_access_method(
        &self,
        _access: FrozenCatalogAccess,
        _name: &String,
    ) -> Option<DeletedCatalogBinding<'_, AccessMethod>> {
        None
    }

    fn frozen_visit_local_access_methods(
        &self,
        _access: FrozenCatalogAccess,
        _visit: &mut dyn FnMut(&AccessMethod),
    ) {
    }

    fn access_method(&self, name: &str) -> Option<&AccessMethod> {
        self.access_methods.get(name)
    }
}

impl<Constraints> crate::context::ConversionInfoRead for TestContext<Constraints> {
    fn conversion(&self, _name: &FullName) -> Option<&Conversion> {
        None
    }

    fn default_conversion(&self, _key: &DefaultConversionKey) -> Option<&FullName> {
        None
    }

    fn frozen_conversion_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<&Conversion> {
        None
    }

    fn frozen_deleted_conversion_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, Conversion>> {
        None
    }

    fn frozen_conversion_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: ConversionId,
    ) -> Option<&FullName> {
        None
    }

    fn conversion_by_id(&self, _id: ConversionId) -> Option<&Conversion> {
        None
    }
}
impl<Constraints> crate::context::ConversionInfoWrite for TestContext<Constraints> {}

impl<Constraints> crate::context::TextSearchTemplateInfoRead for TestContext<Constraints> {
    fn text_search_template(&self, name: &FullName) -> Option<&TextSearchTemplate> {
        self.text_search_templates.get(name)
    }

    fn text_search_template_by_id(&self, id: TextSearchTemplateId) -> Option<&TextSearchTemplate> {
        self.text_search_templates
            .values()
            .find(|template| template.id() == id)
    }

    fn deleted_text_search_template(
        &self,
        _name: &FullName,
    ) -> Option<TextSearchTemplateDeletion<'_>> {
        None
    }
}

impl<Constraints> crate::context::TextSearchParserInfoRead for TestContext<Constraints> {
    fn text_search_parser(&self, name: &FullName) -> Option<&TextSearchParser> {
        self.text_search_parsers.get(name)
    }

    fn text_search_parser_by_id(&self, id: TextSearchParserId) -> Option<&TextSearchParser> {
        self.text_search_parsers.by_id(id)
    }

    fn deleted_text_search_parser(&self, name: &FullName) -> Option<TextSearchParserDeletion<'_>> {
        self.text_search_parsers.deleted(name)
    }
}

impl<Constraints> crate::context::TextSearchConfigurationInfoRead for TestContext<Constraints> {
    fn frozen_configuration_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&TextSearchConfiguration> {
        self.text_search_configurations
            .frozen_configuration_binding(key)
    }

    fn frozen_deleted_configuration_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchConfiguration>> {
        self.text_search_configurations
            .frozen_deleted_configuration_binding(key)
    }

    fn frozen_configuration_key(
        &self,
        _access: FrozenCatalogAccess,
        id: TextSearchConfigurationId,
    ) -> Option<&FullName> {
        self.text_search_configurations.frozen_configuration_key(id)
    }

    fn text_search_configuration_binding(
        &self,
        id: TextSearchConfigurationId,
    ) -> Option<(&FullName, &TextSearchConfiguration)> {
        self.text_search_configurations.by_id(id)
    }

    fn text_search_configuration(&self, name: &FullName) -> Option<&TextSearchConfiguration> {
        self.text_search_configurations.get(name)
    }
}
impl<Constraints> crate::context::TextSearchDictionaryInfoRead for TestContext<Constraints> {
    fn frozen_visit_local_text_search_dictionaries(
        &self,
        _access: FrozenCatalogAccess,
        visit: &mut dyn FnMut(&TextSearchDictionary),
    ) {
        #[cfg(not(test))]
        self.text_search_dictionaries.visit_local(visit);
        #[cfg(test)]
        let _ = visit;
    }

    fn frozen_dictionary_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<&TextSearchDictionary> {
        self.text_search_dictionaries.frozen_dictionary_binding(key)
    }

    fn frozen_deleted_dictionary_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchDictionary>> {
        self.text_search_dictionaries
            .frozen_deleted_dictionary_binding(key)
    }

    fn frozen_dictionary_key(
        &self,
        _access: FrozenCatalogAccess,
        id: TextSearchDictionaryId,
    ) -> Option<&FullName> {
        self.text_search_dictionaries.frozen_dictionary_key(id)
    }

    fn text_search_dictionary_by_id(
        &self,
        id: TextSearchDictionaryId,
    ) -> Option<&TextSearchDictionary> {
        self.text_search_dictionaries.by_id(id)
    }
    fn text_search_dictionary(&self, name: &FullName) -> Option<&TextSearchDictionary> {
        self.text_search_dictionaries.get(name)
    }
}

impl crate::context::AccessMethodInfoWrite for TestParseContext {
    fn register_access_method(mut self, definition: &AccessMethodDefinition) -> Self {
        let method = AccessMethod::from_definition(definition, &self);
        self.access_methods
            .insert(definition.name().to_owned(), method);
        self
    }
}

impl crate::context::TextSearchTemplateInfoWrite for TestParseContext {
    fn register_text_search_template(mut self, definition: &TextSearchTemplateDefinition) -> Self {
        let template = TextSearchTemplate::from_definition(definition, &self);
        self.text_search_templates
            .insert(template.name().clone(), template);
        self
    }
}

impl crate::context::TextSearchParserInfoWrite for TestParseContext {
    fn register_text_search_parser(mut self, definition: &TextSearchParserDefinition) -> Self {
        let parser = TextSearchParser::from_definition(definition, &self);
        self.text_search_parsers.insert(&parser);
        self
    }
}

impl crate::context::TextSearchConfigurationInfoWrite for TestParseContext {
    fn update_text_search_configuration(
        mut self,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        if let Some((name, previous)) = self.text_search_configurations.by_id(definition.id()) {
            let name = name.clone();
            let configuration = previous.updated_from_definition(definition);
            self.text_search_configurations.insert(&name, configuration);
        }
        self
    }
    fn register_text_search_configuration(
        mut self,
        name: &FullName,
        definition: &TextSearchConfigurationDefinition,
    ) -> Self {
        let configuration = TextSearchConfiguration::from_definition(definition, &self);
        self.text_search_configurations.insert(name, configuration);
        self
    }
}
impl crate::context::TextSearchDictionaryInfoWrite for TestParseContext {
    fn register_text_search_dictionary(
        mut self,
        definition: &TextSearchDictionaryDefinition,
    ) -> Self {
        let dictionary = TextSearchDictionary::from_definition(definition, &self);
        self.text_search_dictionaries.insert(&dictionary);
        self
    }
}

impl<Constraints> crate::context::ForeignServerInfoRead for TestContext<Constraints> {
    fn frozen_server_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ForeignServerBinding> {
        self.foreign_servers.frozen_server_binding(key)
    }

    fn frozen_deleted_server_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignServerBinding>> {
        self.foreign_servers.frozen_deleted_server_binding(key)
    }

    fn frozen_server_key(
        &self,
        _access: FrozenCatalogAccess,
        id: ForeignServerId,
    ) -> Option<&String> {
        self.foreign_servers.frozen_server_key(id)
    }

    fn has_user_mapping(&self, key: &UserMappingIdentity) -> bool {
        self.user_mappings.contains(key)
    }
    fn foreign_server_by_id(&self, id: ForeignServerId) -> Option<&ForeignServerBinding> {
        self.foreign_servers.by_id(id)
    }
    fn foreign_server(&self, name: &str) -> Option<&ForeignServerBinding> {
        self.foreign_servers.get(name)
    }
}

impl<Constraints> crate::context::ForeignTableInfoRead for TestContext<Constraints> {
    fn foreign_table(&self, key: &FullName) -> Option<&ForeignTable> {
        self.foreign_tables.get(key)
    }
    fn foreign_table_binding(&self, id: ForeignTableId) -> Option<ForeignTableBinding<'_>> {
        let (name, table) = self
            .foreign_tables
            .iter()
            .find(|(_, table)| table.id() == id)?;
        Some(ForeignTableBinding::new(name, table))
    }
}
impl crate::context::ForeignTableInfoWrite for TestParseContext {
    fn apply_foreign_table(
        &mut self,
        id: ForeignTableId,
        actions: &ForeignActions,
    ) -> Result<(), AnalysisError> {
        let Some(binding) = ForeignTableInfoRead::foreign_table_binding(self, id) else {
            return AnalysisError::raise_unexpected_none("bound foreign table");
        };
        let name = binding.name().clone();
        let mut table = binding.definition().clone();
        if table.name() != &name {
            table.rebind_name(name.clone());
        }
        table.apply_actions(actions, self)?;
        self.foreign_tables.insert(table.name().clone(), table);
        Ok(())
    }
    fn register_foreign_table(
        &mut self,
        table: &ForeignTableDefinition,
    ) -> Result<(), AnalysisError> {
        let installed = ForeignTable::from_foreign_table_definition(table, self);
        self.foreign_tables.insert(table.name().clone(), installed);
        Ok(())
    }
}
impl crate::context::ForeignServerInfoWrite for TestParseContext {
    fn register_user_mapping(&mut self, key: &UserMappingIdentity) {
        self.user_mappings.insert(key);
    }
    fn remove_user_mapping(&mut self, key: &UserMappingIdentity) {
        self.user_mappings.remove(key, self.source.as_ref());
    }
    fn register_foreign_server(&mut self, definition: &ForeignServerDefinition) {
        let installed = ForeignServer::from_foreign_server_definition(definition, self);
        let id = self.foreign_servers.insert(installed);
        self.ownership.insert(&id.ownership());
    }
}

impl<Constraints> crate::context::EventTriggerInfoRead for TestContext<Constraints> {
    #[cfg(test)]
    fn test_event_triggers(&self, _access: FrozenCatalogAccess) -> Option<&EventTriggerCatalog> {
        Some(&self.event_triggers)
    }

    fn frozen_event_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&EventTriggerBinding> {
        self.event_triggers.frozen_event_trigger_binding(key)
    }

    fn frozen_deleted_event_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, EventTriggerBinding>> {
        self.event_triggers
            .frozen_deleted_event_trigger_binding(key)
    }

    fn frozen_event_trigger_key(
        &self,
        _access: FrozenCatalogAccess,
        id: EventTriggerId,
    ) -> Option<&String> {
        self.event_triggers.frozen_event_trigger_key(id)
    }

    fn event_trigger_id(&self, name: &str) -> Option<EventTriggerId> {
        self.event_triggers.id(name)
    }

    fn event_trigger_by_id(&self, id: EventTriggerId) -> Option<(&str, &EventTrigger)> {
        self.event_triggers.by_id(id)
    }
    fn event_trigger(&self, name: &str) -> Option<&EventTrigger> {
        self.event_triggers.get(name)
    }
}

impl crate::context::EventTriggerInfoWrite for TestParseContext {
    fn apply_event_trigger_change(
        &mut self,
        change: &EventTriggerChange,
    ) -> Result<(), AnalysisError> {
        self.event_triggers.apply_change(change)
    }
    fn remove_event_trigger(&mut self, change: &EventTriggerChange) -> Result<(), AnalysisError> {
        self.event_triggers
            .remove(change.name(), change.removal_source().source_span());
        Ok(())
    }
    fn register_event_trigger(&mut self, definition: &EventTriggerDefinition) {
        let trigger = EventTrigger::from_definition(definition, self);
        self.event_triggers.register(definition.name(), &trigger);
    }
}

impl<Constraints> crate::context::ForeignDataWrapperInfoRead for TestContext<Constraints> {
    fn frozen_wrapper_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ForeignDataWrapperBinding> {
        self.foreign_data_wrappers.frozen_wrapper_binding(key)
    }

    fn frozen_deleted_wrapper_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignDataWrapperBinding>> {
        self.foreign_data_wrappers
            .frozen_deleted_wrapper_binding(key)
    }

    fn frozen_wrapper_key(
        &self,
        _access: FrozenCatalogAccess,
        id: ForeignDataWrapperId,
    ) -> Option<&String> {
        self.foreign_data_wrappers.frozen_wrapper_key(id)
    }

    fn foreign_data_wrapper_id(&self, name: &str) -> Option<ForeignDataWrapperId> {
        self.foreign_data_wrappers.id(name)
    }
    fn foreign_data_wrapper_by_id(&self, id: ForeignDataWrapperId) -> Option<&ForeignDataWrapper> {
        self.foreign_data_wrappers.by_id(id)
    }
    fn foreign_data_wrapper(&self, name: &str) -> Option<&ForeignDataWrapper> {
        self.foreign_data_wrappers.get(name)
    }
}

impl crate::context::ForeignDataWrapperInfoWrite for TestParseContext {
    fn apply_drop_foreign_data_wrapper(
        self,
        _statement: &DropForeignDataWrapper,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("test context does not apply wrapper removals")
    }
    fn register_foreign_data_wrapper(mut self, definition: &CreateForeignDataWrapper) -> Self {
        let installed = ForeignDataWrapper::from_create_foreign_data_wrapper(definition, &self);
        let id = self.foreign_data_wrappers.insert(installed);
        self.ownership.insert(&id.ownership());
        self
    }
}

impl<Constraints: std::fmt::Debug> crate::context::RuleInfoRead for TestContext<Constraints> {
    #[cfg(test)]
    fn test_rules(&self, _access: FrozenCatalogAccess) -> Option<&RuleCatalog> {
        Some(&self.rules)
    }

    fn frozen_rule_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<Option<&RuleBinding>> {
        self.rules.frozen_rule_binding(key)
    }

    fn frozen_deleted_rule_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, RuleBinding>> {
        self.rules.frozen_deleted_rule_binding(key)
    }

    fn frozen_rule_key(&self, _access: FrozenCatalogAccess, id: RuleId) -> Option<&String> {
        self.rules.frozen_rule_key(id)
    }

    fn rule(&self, identity: &RuleIdentity) -> Option<&Rule> {
        self.rules
            .entry(&identity.clone().bind_in_catalog(self))
            .flatten()
    }
}
impl crate::context::RuleInfoWrite for TestParseContext {
    fn store_rule(&mut self, identity: &RuleIdentity, definition: Option<&Rule>) {
        if let Some(rule) = definition {
            let identity = identity.clone().bind_in_catalog(self);
            self.rules.store(identity.clone(), rule);
            if let Some(owner) = identity.dependency_owner() {
                let identity = Arc::new(identity);
                self.register_owned(
                    owner,
                    DependencyIdentity::Rule(identity.clone()),
                    if rule.event() == RuleEvent::select() {
                        DependencyKind::Internal
                    } else {
                        DependencyKind::Owned
                    },
                    Arc::new(DependentRule::new(identity)),
                );
            }
        } else {
            self.remove_rule_definition(identity, None);
        }
    }
    fn remove_rule_definition(
        &mut self,
        identity: &RuleIdentity,
        source: Option<&SourcePathWithSpan>,
    ) {
        let identity = identity.clone().bind_in_catalog(self);
        self.clear_owned(&DependencyIdentity::Rule(Arc::new(identity.clone())));
        self.rules.remove(&identity, source);
    }
}

impl<Constraints: std::fmt::Debug> crate::context::TriggerInfoRead for TestContext<Constraints> {
    fn internal_trigger_mode(&self, _identity: &InternalTriggerIdentity) -> ActivationMode {
        ActivationMode::Ordinary
    }

    #[cfg(test)]
    fn test_triggers(&self, _access: FrozenCatalogAccess) -> Option<&TriggerCatalog> {
        Some(&self.triggers)
    }

    fn frozen_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<Option<&TriggerBinding>> {
        self.triggers.frozen_trigger_binding(key)
    }

    fn frozen_deleted_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TriggerBinding>> {
        self.triggers.frozen_deleted_trigger_binding(key)
    }

    fn frozen_trigger_key(&self, _access: FrozenCatalogAccess, id: TriggerId) -> Option<&String> {
        self.triggers.frozen_trigger_key(id)
    }

    fn relation_activation_triggers(
        &self,
        relation: &FullName,
        _scope: TriggerInventoryScope,
    ) -> Result<Vec<TriggerInventoryMember>, AnalysisError> {
        Ok(self.activation_triggers[relation].clone())
    }

    fn named_activation_trigger(&self, identity: &TriggerIdentity) -> Option<TriggerIdentity> {
        let relation = identity.relation()?;
        self.activation_triggers[relation]
            .iter()
            .filter_map(TriggerInventoryMember::named_identity)
            .find(|id| *id == identity)
            .cloned()
    }

    fn partition_trigger_clones(&self, identity: &TriggerIdentity) -> Vec<TriggerIdentity> {
        self.partition_trigger_clones[identity].clone()
    }

    fn trigger(&self, identity: &TriggerIdentity) -> Option<&Trigger> {
        self.triggers.entry(identity).flatten()
    }
}

impl<Constraints: std::fmt::Debug> crate::context::TransformationInfoRead
    for TestContext<Constraints>
{
    #[cfg(test)]
    fn test_transforms(&self, _access: FrozenCatalogAccess) -> Option<&TransformCatalog> {
        Some(&self.transforms)
    }

    fn frozen_transform_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&TransformBinding> {
        self.transforms.frozen_transform_binding(key)
    }

    fn frozen_deleted_transform_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TransformBinding>> {
        self.transforms.frozen_deleted_transform_binding(key)
    }

    fn frozen_transform_key(
        &self,
        _access: FrozenCatalogAccess,
        id: TransformId,
    ) -> Option<&String> {
        self.transforms.frozen_transform_key(id)
    }

    fn transformation(&self, key: &TransformIdentity) -> Option<&Transform> {
        self.transforms.get(key)
    }
}

impl<Constraints> crate::context::SchemaInfoRead for TestContext<Constraints> {
    fn sqlite_database(&self, name: &str) -> Option<SchemaName> {
        if let Some(database) = self
            .sqlite_attachments
            .iter()
            .find(|database| database.as_str().eq_ignore_ascii_case(name))
        {
            return Some(database.clone());
        }
        ["main", "temp"]
            .into_iter()
            .find(|database| database.eq_ignore_ascii_case(name))
            .map(SchemaName::from)
    }

    fn visit_schema_keys(&self, _visit: &mut dyn FnMut(&FullName, Option<&str>)) {}

    fn schema_members(&self, _schema: &str) -> Vec<SchemaMember<'_>> {
        // This test context does not register schema dependencies.
        Vec::new()
    }
}

impl<Constraints: std::fmt::Debug> crate::context::LanguageInfoRead for TestContext<Constraints> {
    fn language_definition(&self, _name: &FullName) -> Option<&Language> {
        None
    }

    fn language_binding(
        &self,
        _access: FrozenCatalogAccess,
        _name: &FullName,
    ) -> Option<&LanguageBinding> {
        None
    }

    fn deleted_language_binding(
        &self,
        _access: FrozenCatalogAccess,
        _name: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, LanguageBinding>> {
        None
    }

    fn language_binding_key(&self, _access: FrozenCatalogAccess, _id: u64) -> Option<&FullName> {
        None
    }
}

impl<Constraints: std::fmt::Debug> crate::context::dependency::DependencyInfoRead
    for TestContext<Constraints>
{
    fn registered_dependents(&self, target: &DependencyIdentity) -> &[DependencyRegistration] {
        self.dependencies.get(target).unwrap_or(&[])
    }

    fn dependency_targets(&self, dependent: &DependencyIdentity) -> &[DependencyIdentity] {
        self.dependencies.sources(dependent).unwrap_or(&[])
    }
}

impl<Constraints: std::fmt::Debug> BaseParseContext for TestContext<Constraints> {
    fn metadata(&self) -> &::sql_fun_core::SqlFunMetadata {
        static DEFAULT_METADATA: std::sync::LazyLock<::sql_fun_core::SqlFunMetadata> =
            std::sync::LazyLock::new(|| {
                ::sql_fun_core::SqlFunMetadataCollection::load_from(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/sql_fun.metadata.toml"
                ))
                .expect("default test metadata")
                .remove("default")
                .expect("default datasource")
            });
        self.metadata.as_ref().unwrap_or(&DEFAULT_METADATA)
    }

    fn get_args(&self) -> &sql_fun_core::SqlFunArgs {
        static ARGS: std::sync::LazyLock<::sql_fun_core::SqlFunArgs> =
            std::sync::LazyLock::new(|| {
                ::sql_fun_core::SqlFunArgs::builder(&std::collections::HashMap::new())
                    .unwrap()
                    .build()
                    .unwrap()
            });
        &ARGS
    }

    fn get_source_file_path(&self) -> Option<&std::path::Path> {
        todo!()
    }
}

impl TypeInfoWrite for TestParseContext {
    fn apply_drop_type(self, _drop: &DropType) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn insert_table_ref_type(&mut self, name: &TableName, _id: TableId) {
        self.table_ref_types.push(name.clone());
    }

    fn insert_create_composite_type(
        &mut self,
        _name: &FullName,
        _create_comp_type: &CreateCompositeType,
    ) {
        todo!()
    }

    fn insert_create_domain(&mut self, _name: &FullName, _create_domain: &CreateDomain) {
        todo!()
    }

    fn insert_shell_or_base_type(&mut self, _name: &FullName, _definition: &TypeDefinition) {
        todo!()
    }

    fn move_type_to_schema(
        &mut self,
        _id: TypeId,
        _new: &FullName,
        _array_destination: Option<&FullName>,
    ) -> Result<(), AnalysisError> {
        todo!()
    }

    fn replace_type_settings(&mut self, name: &FullName, definition: &Type) {
        let _ = (name, definition);
    }

    fn insert_create_enum(&mut self, _name: &FullName, _create_enum_type: &CreateEnum) {
        todo!()
    }
}

impl SequenceInfoWrite for TestParseContext {
    fn apply_alter_sequence(self, _alter_seq: &AlterSequence) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_drop_sequence(self, _statement: &DropSequence) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_create_sequence(
        mut self,
        create_sequence: &CreateSequence,
    ) -> Result<Self, AnalysisError> {
        let key = self.apply_default_schema(create_sequence.name())?;
        let sequence =
            Sequence::from_create_sequence(&create_sequence.with_catalog_name(&key), &self);
        self.sequence_definitions.insert(key, sequence);
        Ok(self)
    }
}

impl FunctionInfoWrite for TestParseContext {
    fn apply_validated_drop_function(
        self,
        _statement: &DropFunction,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support DROP FUNCTION")
    }

    fn apply_validated_drop_procedure(
        self,
        _statement: &DropProcedure,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support DROP PROCEDURE")
    }

    fn apply_validated_alter_function(
        self,
        _statement: &AlterFunction,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input(
            "catalog does not support ALTER FUNCTION attribute change",
        )
    }

    fn apply_validated_alter_procedure(
        self,
        _statement: &AlterProcedure,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support ALTER PROCEDURE")
    }

    fn apply_function_view_rows(
        self,
        _function: &CreateFunction,
        _preserves_rows: bool,
    ) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_create_function_impl(
        self,
        _name: &FullName,
        _create_function: &CreateFunction,
        _preserves_rows: bool,
    ) -> Result<Self, AnalysisError> {
        todo!()
    }
}

impl crate::context::TriggerInfoWrite for TestParseContext {
    fn register_trigger(mut self, trigger: &CreateTrigger) -> Result<Self, AnalysisError> {
        let trigger = Trigger::from_definition(trigger, &self);
        if let Some(target) = trigger.target_binding()
            && let Some(owner) = target.dependency_identity()
        {
            let identity = Arc::new(trigger.identity().clone());
            self.register_owned(
                owner,
                DependencyIdentity::Trigger(identity.clone()),
                DependencyKind::Owned,
                Arc::new(DependentTrigger::new(identity)),
            );
        }
        self.triggers.store(&trigger);
        Ok(self)
    }
    fn cancel_trigger(
        mut self,
        identity: &TriggerIdentity,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Self, AnalysisError> {
        self.clear_owned(&DependencyIdentity::Trigger(Arc::new(identity.clone())));
        self.triggers.remove(identity, source);
        Ok(self)
    }
}

impl<Constraints: std::fmt::Debug> crate::context::ParameterTypeHintRead
    for TestContext<Constraints>
{
    fn get_parameter_typehint(&self, index: usize) -> Option<TypeReference> {
        self.parameter_type_hints.lookup(index)
    }
}

impl crate::context::ParameterTypeHintWrite for TestParseContext {
    fn setup_typehinting(&mut self, hints: &[Option<&str>]) -> Result<(), AnalysisError> {
        self.parameter_type_hints = ParameterTypeHints::resolve(hints, self)?;
        Ok(())
    }
}

impl TransformationInfoWrite for TestParseContext {
    fn register_transformation(mut self, definition: &TransformDefinition) -> Self {
        let transform = Transform::from_definition(definition, &self);
        self.transforms.store(&transform);
        self
    }
}

impl<Constraints: std::fmt::Debug> crate::context::TablespaceInfoRead for TestContext<Constraints> {
    fn tablespace(&self, _: &str) -> Option<&Tablespace> {
        None
    }
    fn tablespace_by_id(&self, _: TablespaceId) -> Option<&Tablespace> {
        None
    }
    fn visit_tablespaces(&self, _: &mut dyn FnMut(&Tablespace)) {
        panic!("This is an external-facing API. Internal use is prohibited.");
    }
}

impl crate::context::TablespaceInfoWrite for TestParseContext {
    fn register_relation_tablespace(
        &mut self,
        relation: DependencyIdentity,
        tablespace: TablespaceId,
    ) {
        let DependencyIdentity::Table(id) = relation else {
            panic!("test context only registers table tablespaces");
        };
        let (_, table) = self.get_table_by_id(id).expect("published fixture table");
        assert_eq!(table.resolved_tablespace(), Some(tablespace));
    }

    fn apply_tablespace(self, _: &TablespaceChange) -> Result<Self, AnalysisError> {
        unimplemented!()
    }
}

impl crate::context::OperatorClassInfoWrite for TestParseContext {
    fn apply_drop_operator_class(self, _: &DropOperatorClass) -> Result<Self, AnalysisError> {
        Ok(self)
    }
}

impl crate::context::IndexInfoWrite for TestParseContext {
    fn apply_drop_index(self, _statement: &DropIndex) -> Result<Self, AnalysisError> {
        todo!()
    }
    fn apply_alter_index(mut self, index: &AlterIndex) -> Result<Self, AnalysisError> {
        if index.is_applicable() {
            let binding = index
                .target()
                .ok_or_else(|| AnalysisError::unexpected_input_error("applicable index target"))?;
            let target = binding
                .index_name()
                .ok_or_else(|| AnalysisError::unexpected_input_error("applicable index target"))?;
            let position = self
                .create_indexes
                .iter()
                .position(|item| item.name() == target)
                .ok_or_else(|| {
                    AnalysisError::unexpected_input_error("applicable index definition")
                })?;
            let mut replacement = self.create_indexes[position].clone();
            replacement.apply_alteration(index);
            self.create_indexes[position] = replacement;
        }
        Ok(self)
    }
    fn apply_create_index(self, _create_index: &CreateIndex) -> Result<Self, AnalysisError> {
        if !_create_index.is_applicable() {
            return Ok(self);
        }
        let mut context = self;
        let mut index = _create_index.clone();
        index.bind_pending_table(&context);
        context
            .create_indexes
            .push(Index::from_create_index(&index, &context));
        Ok(context)
    }
}

impl crate::context::CollationInfoWrite for TestParseContext {
    fn install_collation(self, _: &CollationDefinition) -> Self {
        unimplemented!()
    }
    fn apply_drop_collation(self, _: &DropCollation) -> Result<Self, AnalysisError> {
        unimplemented!()
    }
}

impl crate::context::LanguageInfoWrite for TestParseContext {
    fn publish_language_definition(&mut self, _: &LanguageDefinition, _: bool) {}
}

impl crate::context::SearchPathWrite for TestParseContext {
    fn set_search_path(&mut self, search_path: &[SchemaName]) {
        self.search_path = search_path.to_vec();
    }
}

impl ParseContext for TestParseContext {
    fn lint_configuration(&self) -> &::sql_fun_core::LintConfigurations {
        &self.lint_configuration
    }

    fn apply_creation_group<F>(self, operation: F) -> Result<AstAndContextPair<Self>, AnalysisError>
    where
        F: FnOnce(Self) -> Result<AstAndContextPair<Self>, AnalysisError>,
    {
        // Schema publication tests use SchemaFileContext. This fixture records
        // direct calls rather than implementing the production catalog layers.
        operation(self)
    }

    fn resolve_cursor(&self, name: &str) -> Option<&CursorInfo> {
        self.cursors.cursor(name)
    }
    fn bind_cursor(&mut self, name: &str, info: &CursorInfo) {
        self.cursors.bind(name, info);
    }
    fn remove_cursor(&mut self, name: &str) {
        self.cursors.remove(name);
    }
    fn analysis_state(&self) -> &AnalysisState {
        &self.analysis_state
    }
    fn analysis_state_mut(&mut self) -> &mut AnalysisState {
        &mut self.analysis_state
    }

    fn parameter_constraints(&self) -> &ParameterConstraints {
        &self.parameter_constraints
    }

    fn set_parameter_constraints(&mut self, constraints: &ParameterConstraints) {
        self.parameter_constraints = constraints.clone();
    }

    fn retain_catalog(&self) -> FrozenBaseContext {
        let mut catalog = self.clone();
        catalog.cursors = Default::default();
        catalog.analysis_state = Default::default();
        catalog.freeze()
    }

    fn freeze(mut self) -> FrozenBaseContext {
        self.problems.clear();
        self.parameter_constraints = ParameterConstraints::default();
        self.parameter_type_hints = Default::default();
        self.report_failure_after = None;
        FrozenBaseContext::new(TestContext {
            lint_configuration: self.lint_configuration,
            rules: self.rules,
            dependencies: self.dependencies,
            ownership: self.ownership,
            transforms: self.transforms,
            extension_memberships: self.extension_memberships,
            triggers: self.triggers,
            activation_triggers: self.activation_triggers,
            partition_trigger_clones: self.partition_trigger_clones,
            access_methods: self.access_methods,
            text_search_templates: self.text_search_templates,
            text_search_parsers: self.text_search_parsers,
            text_search_configurations: self.text_search_configurations,
            text_search_dictionaries: self.text_search_dictionaries,
            event_triggers: self.event_triggers,
            foreign_data_wrappers: self.foreign_data_wrappers,
            foreign_tables: self.foreign_tables,
            foreign_servers: self.foreign_servers,
            user_mappings: self.user_mappings,
            masters: self.masters,
            function_set_properties: self.function_set_properties,
            sampling_methods: self.sampling_methods,
            collation_results: self.collation_results,
            operator_class_results: self.operator_class_results,
            expected_conflict_target: self.expected_conflict_target,
            expected_conflict_modifiers: self.expected_conflict_modifiers,
            conflict_arbiters: self.conflict_arbiters,
            metadata: self.metadata,
            cast_declarations: self.cast_declarations,
            operator_op_results: self.operator_op_results,
            operator_ids: self.operator_ids,
            search_path: self.search_path,
            type_definitions: self.type_definitions,
            forbid_type_enumeration: self.forbid_type_enumeration,
            ordered_types: self.ordered_types,
            array_elements: self.array_elements,
            table_definitions: self.table_definitions,
            view_definitions: self.view_definitions,
            view_delete_support: self.view_delete_support,
            view_update_support: self.view_update_support,
            view_insert_support: self.view_insert_support,
            view_merge_support: self.view_merge_support,
            function_definitions: self.function_definitions,
            aggregate_functions: self.aggregate_functions,
            sequence_definitions: self.sequence_definitions,
            function_row_properties: self.function_row_properties,
            alter_tables: self.alter_tables,
            drop_tables: self.drop_tables,
            create_indexes: self.create_indexes,
            sqlite_attachments: self.sqlite_attachments,
            turso_custom_method_indexes: self.turso_custom_method_indexes,
            turso_backing_indexes: self.turso_backing_indexes,
            turso_locale_collations: self.turso_locale_collations,
            index_collations: self.index_collations,
            problems: self.problems,
            cursors: self.cursors,
            analysis_state: self.analysis_state,
            parameter_constraints: (),
            parameter_type_hints: self.parameter_type_hints,
            report_failure_after: self.report_failure_after,
            source: self.source,
            table_ref_types: self.table_ref_types,
        })
    }

    fn set_statement_span(&mut self, _statement_span: StringSpan) {
        todo!()
    }

    fn set_source_file(&mut self, _source_access_service: Box<dyn SourceAccessService>) {
        todo!()
    }

    fn replayed_setting(&self, _: &str) -> Option<&SemScalarExpr> {
        None
    }

    fn apply_variable_set(self, _variable_set: &VariableSet) -> Result<Self, AnalysisError> {
        todo!()
    }
}

#[cfg(test)]
mod test_search_path {
    use crate::{
        context::{SearchPathRead, SearchPathWrite},
        names::SchemaName,
        test_helpers::test_parse_context::TestParseContext,
    };

    #[test]
    fn replaces_search_path_and_updates_default_schema() {
        let mut context = TestParseContext::default();
        context.set_search_path(&[SchemaName::from("public")]);
        let replacement = vec![SchemaName::from("app"), SchemaName::from("pg_catalog")];
        context.set_search_path(&replacement);
        assert_eq!(context.get_search_path(), replacement);
        assert_eq!(context.get_default_schema(), Some(SchemaName::from("app")));

        context.set_search_path(&[]);
        assert!(context.get_search_path().is_empty());
        assert_eq!(context.get_default_schema(), None);
    }
}

impl TestParseContext {
    /// setup [FunctionInfoRead::get_function_impl] result
    pub fn set_get_function_impl_result(
        &mut self,
        name: &FullName,
        overloads: &FunctionOverloadCollection,
    ) {
        let mut bound = Vec::new();
        for overload in overloads {
            let mut existing_id = None;
            if let Some(previous) = self.function_definitions.get(name) {
                for candidate in previous {
                    if candidate.identity_arguments() == overload.identity_arguments() {
                        existing_id = candidate.routine_id();
                        break;
                    }
                }
            }
            let id = existing_id.unwrap_or_else(RoutineId::allocate);
            bound.push(overload.clone().with_routine_id(id));
        }
        self.function_definitions
            .insert(name.clone(), FunctionOverloadCollection::new(&bound));
    }

    pub(crate) fn setup_aggregate(&mut self, name: &str, overloads: &[OverloadVariant]) {
        let name = self.setup_function(name, overloads);
        self.aggregate_functions.insert(name);
    }
    pub(crate) fn set_function_row_property(
        &mut self,
        name: &FullName,
        overload: &OverloadVariant,
        preserves_rows: bool,
    ) {
        self.function_row_properties
            .insert((name.clone(), overload.clone()), preserves_rows);
    }

    /// Register a scalar function whose single argument and result share one type.
    pub(crate) fn setup_identity_function(&mut self, name: &str, ty: &TypeReference) {
        let overload = OverloadVariant::new(
            &Some(ty.clone()),
            &vec![FunctionParam::new_input_param(
                &None,
                &Some(ty.clone()),
                &None,
            )],
            false,
            false,
        );
        self.setup_function(name, &[overload]);
    }

    /// Remove a type fact from a deliberately minimal fixture catalog.
    pub(crate) fn remove_fixture_type(&mut self, ty: &TypeReference) {
        self.type_definitions
            .remove(ty.full_name().expect("nominal type"));
    }

    /// setup function overload collection with variants
    pub fn setup_function(&mut self, name: &str, overloads: &[OverloadVariant]) -> FullName {
        let name = FullName::with_schema("public", name);
        // This helper declares ordinary scalar routines; SRF/kind fixtures override
        // these properties explicitly when registering their intended behavior.
        for overload in overloads {
            self.set_function_returns_set(&name, overload, false);
            self.set_function_row_property(&name, overload, true);
        }
        let overloads = FunctionOverloadCollection::new(overloads);
        self.set_get_function_impl_result(&name, &overloads);
        name
    }

    /// number of reported problems
    #[must_use]
    pub fn reported_problem_count(&self) -> usize {
        self.problems.len()
    }
}

impl TestParseContext {
    /// Build a scalar expression's data-source scope from a SQL FROM body.
    pub fn scalar_scope_from_sql(from_sql: &str) -> Result<(FromClause, Self), AnalysisError> {
        let mut context = Self::default();
        context.set_source_path_with_span(&source_span());
        let syntax = ast_query::postgres(&format!("select 1 from {from_sql}"))?;
        let QueryBody::Select(select) = syntax.body() else {
            unreachable!("SELECT fixture")
        };
        let from = DataSource::from_ast_list(select.from(), &mut context, &WithClause::default())?;
        Ok((from, context))
    }
}

impl TestParseContext {
    pub(crate) fn set_view_insert_support(&mut self, name: &FullName, support: &ViewInsertSupport) {
        self.view_insert_support
            .insert(name.clone(), support.clone());
    }
}
impl<Constraints: std::fmt::Debug> crate::context::ViewInsertInfoRead for TestContext<Constraints> {
    fn view_insert_support(&self, view: &FullName) -> Option<&ViewInsertSupport> {
        self.view_insert_support.get(view)
    }
}

impl<Constraints: std::fmt::Debug> crate::context::ViewUpdateInfoRead for TestContext<Constraints> {
    fn view_update_support(&self, view: &FullName) -> Option<&ViewUpdateSupport> {
        self.view_update_support.get(view)
    }
}

impl TestParseContext {
    pub(crate) fn set_view_update_support(&mut self, name: &FullName, support: &ViewUpdateSupport) {
        self.view_update_support
            .insert(name.clone(), support.clone());
    }
}

impl<Constraints: std::fmt::Debug> crate::context::ViewDeleteInfoRead for TestContext<Constraints> {
    fn view_delete_support(&self, view: &FullName) -> ViewDeleteSupport {
        self.view_delete_support
            .get(view)
            .expect("explicit view DELETE capability fixture")
            .clone()
    }
}

impl<Constraints: std::fmt::Debug> crate::context::ViewMergeInfoRead for TestContext<Constraints> {
    fn view_merge_support(&self, view: &FullName) -> ViewMergeSupport {
        self.view_merge_support
            .get(view)
            .expect("explicit view MERGE capability fixture")
            .clone()
    }
}

impl TestParseContext {
    pub(crate) fn set_view_delete_support(&mut self, name: &FullName, support: &ViewDeleteSupport) {
        self.view_delete_support
            .insert(name.clone(), support.clone());
    }

    pub(crate) fn set_view_merge_support(&mut self, name: &FullName, support: &ViewMergeSupport) {
        self.view_merge_support
            .insert(name.clone(), support.clone());
    }
}

impl<Constraints: std::fmt::Debug> crate::context::RoleInfoRead for TestContext<Constraints> {
    fn role_by_name(&self, name: &str) -> Option<&CatalogRole> {
        self.ownership.role(name)
    }
}
impl<Constraints: std::fmt::Debug> crate::context::OwnershipInfoRead for TestContext<Constraints> {
    fn large_object_privilege_declarations(&self, _oid: u32) -> &[ObjectPrivilegeDeclaration] {
        &[]
    }

    fn schema_is_system_required(&self, _name: &str) -> bool {
        false
    }

    fn schema_comment(&self, _name: &str) -> Option<&str> {
        None
    }

    fn schema_definition(&self, _name: &str) -> Option<&Schema> {
        None
    }

    fn frozen_exact_ownership(
        &self,
        _access: FrozenCatalogAccess,
        identity: &OwnershipIdentity,
    ) -> Option<&OwnedObjectDefinition> {
        self.ownership.get(identity)
    }

    fn routine_identity_by_id(&self, id: RoutineId) -> Option<OwnershipIdentity> {
        for (name, overloads) in &self.function_definitions {
            for overload in overloads {
                if overload.routine_id() == Some(id) {
                    return Some(OwnershipIdentity::with_arguments(
                        ObjectKind::FUNCTION,
                        name,
                        &overload.identity_arguments(),
                    ));
                }
            }
        }
        None
    }

    fn ownership_definitions(
        &self,
        kind: ObjectKind,
        name: &FullName,
    ) -> Vec<OwnedObjectDefinition> {
        if kind == ObjectKind::FOREIGN_DATA_WRAPPER {
            let Some(id) = self.foreign_data_wrappers.id(name.name().as_str()) else {
                return Vec::new();
            };
            return self
                .ownership
                .get(&OwnershipIdentity::foreign_data_wrapper(id))
                .cloned()
                .into_iter()
                .collect();
        }
        if kind == ObjectKind::FOREIGN_SERVER {
            let Some(server) = self.foreign_servers.get(name.name().as_str()) else {
                return Vec::new();
            };
            return self
                .ownership
                .get(&OwnershipIdentity::foreign_server(server.id()))
                .cloned()
                .into_iter()
                .collect();
        }
        let supplied = self.ownership.definitions(kind, name);
        if supplied.is_empty() {
            model_definitions(self, kind, name)
        } else {
            supplied
        }
    }
    fn routine_definitions(&self, name: &FullName) -> Vec<Function> {
        self.get_function_impl(name)
            .map_or_else(Vec::new, |overloads| {
                Function::from_definition(&CreateFunction::new(name, &overloads, &None))
                    .split_definitions()
            })
    }
}

impl<Constraints: std::fmt::Debug> crate::context::ObjectInfoRead for TestContext<Constraints> {
    fn resolve_relation_name(&self, name: &FullName) -> Option<FullName> {
        resolve_relation_name(self, name)
    }

    fn local_named_objects(&self, _visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        panic!("This API is for external use only");
    }

    fn sqlite_relation_identity(&self, name: &FullName) -> Option<FullName> {
        for (candidate, definition) in &self.table_definitions {
            if candidate.sqlite_eq(name) && definition.is_some() {
                return Some(candidate.clone());
            }
        }
        for (candidate, definition) in &self.view_definitions {
            if candidate.sqlite_eq(name) && definition.is_some() {
                return Some(candidate.clone());
            }
        }
        None
    }

    fn object_kind(&self, name: &FullName) -> Option<Kind> {
        if self.get_table_impl(name).is_some() {
            Some(Kind::table())
        } else if let Some(view) = self.get_view_impl(name) {
            if view.is_materialized() {
                Some(Kind::materialized_view())
            } else {
                Some(Kind::view())
            }
        } else if self.get_sequence_impl(name).is_some() {
            Some(Kind::sequence())
        } else if self.get_index_impl(name).is_some() {
            Some(Kind::index())
        } else {
            None
        }
    }
}
impl<Constraints: std::fmt::Debug> crate::context::ExtensionInfoRead for TestContext<Constraints> {
    fn extension_schema(&self, _name: &str) -> Option<&str> {
        None
    }

    fn extension_definition(&self, _name: &str) -> Option<ExtensionDefinition<'_>> {
        None
    }

    #[cfg(test)]
    fn test_extensions(&self, _access: FrozenCatalogAccess) -> Option<&ExtensionCatalog> {
        None
    }

    fn frozen_extension_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&ExtensionBinding> {
        None
    }

    fn frozen_deleted_extension_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ExtensionBinding>> {
        None
    }

    fn frozen_extension_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: ExtensionId,
    ) -> Option<&String> {
        None
    }

    fn active_extension_id(&self) -> Option<ExtensionId> {
        None
    }
    fn extension_definition_by_id(&self, _: ExtensionId) -> Option<ExtensionDefinition<'_>> {
        None
    }
    fn extension_name_by_id(&self, _: ExtensionId) -> Option<&str> {
        None
    }
    fn extension_exists(&self, _: &str) -> bool {
        false
    }

    fn extension_membership_history(
        &self,
        member: &OwnershipIdentity,
    ) -> &[ExtensionMembershipChange] {
        self.extension_memberships
            .get(member)
            .map_or(&[], Vec::as_slice)
    }
}

impl<Constraints> crate::context::CollationInfoRead for TestContext<Constraints> {
    fn sqlite_registered_collation(&self, _name: &FullName) -> Option<FullName> {
        None
    }

    fn turso_locale_collation(&self, name: &FullName) -> Option<FullName> {
        self.turso_locale_collations.get(name).cloned()
    }

    fn resolve_sqlite_collation(&self, _name: &FullName) -> Option<FullName> {
        None
    }

    #[cfg(test)]
    fn test_collations(&self, _access: FrozenCatalogAccess) -> Option<&CollationCatalog> {
        None
    }

    fn frozen_collation_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<&CollationBinding> {
        None
    }

    fn frozen_deleted_collation_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, CollationBinding>> {
        None
    }

    fn frozen_collation_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: CollationId,
    ) -> Option<&FullName> {
        None
    }
}

impl<Constraints> crate::context::OperatorClassInfoRead for TestContext<Constraints> {
    fn frozen_operator_class_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&OperatorClassBinding> {
        None
    }

    fn frozen_deleted_operator_class_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorClassBinding>> {
        None
    }

    fn frozen_operator_class_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: OperatorClassId,
    ) -> Option<&String> {
        None
    }
}

impl<Constraints> crate::context::UserMappingInfoRead for TestContext<Constraints> {
    #[cfg(test)]
    fn test_mappings(&self, _access: FrozenCatalogAccess) -> Option<&MappingCatalog> {
        Some(&self.user_mappings)
    }

    fn frozen_user_mapping_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&UserMapping> {
        self.user_mappings.frozen_user_mapping_binding(key)
    }

    fn frozen_deleted_user_mapping_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, UserMapping>> {
        self.user_mappings.frozen_deleted_user_mapping_binding(key)
    }

    fn frozen_user_mapping_key(&self, _access: FrozenCatalogAccess, id: u64) -> Option<&String> {
        self.user_mappings.frozen_user_mapping_key(id)
    }
}

impl<Constraints> crate::context::LargeObjectInfoRead for TestContext<Constraints> {
    #[cfg(test)]
    fn test_large_objects(&self, _access: FrozenCatalogAccess) -> Option<&LargeObjectCatalog> {
        None
    }

    fn frozen_large_object_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &u32,
    ) -> Option<&LargeObject> {
        None
    }

    fn frozen_large_object_key(&self, _access: FrozenCatalogAccess, _id: u32) -> Option<&u32> {
        None
    }
}

impl crate::context::CastInfoWrite for TestParseContext {
    fn apply_create_cast(self, _statement: &CreateCast) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support CREATE CAST")
    }

    fn apply_validated_drop_cast(self, _statement: &DropCast) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support DROP CAST")
    }
}

impl crate::context::OperatorInfoWrite for TestParseContext {
    fn apply_validated_create_operator(
        self,
        _statement: &CreateOperator,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support CREATE OPERATOR")
    }

    fn apply_validated_drop_operator(
        self,
        _statement: &DropOperator,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support DROP OPERATOR")
    }

    fn apply_validated_alter_operator(
        self,
        _statement: &AlterOperator,
    ) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support ALTER OPERATOR")
    }
}

impl crate::context::ExtensionInfoWrite for TestParseContext {
    fn apply_create_extension(
        self,
        _create_extension: &CreateExtension,
    ) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_drop_extension(self, _statement: &DropExtension) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_extension_membership(&mut self, change: &ExtensionMembershipChange) {
        let Some(member) = change.member().filter(|_| change.applicable()) else {
            return;
        };
        self.extension_memberships
            .entry(member.clone())
            .or_default()
            .push(change.clone());
    }
}

impl crate::context::RoleInfoWrite for TestParseContext {
    fn insert_role(&mut self, role: &Role) {
        let installed = CatalogRole::from_definition(role, self);
        self.ownership.insert_role(role.name(), &installed);
    }

    fn apply_role_membership(
        self,
        _declaration: &RoleMembershipDeclaration,
    ) -> Result<Self, AnalysisError> {
        Ok(self)
    }
}

impl crate::context::OwnershipInfoWrite for TestParseContext {
    fn insert_owned_object(&mut self, definition: &OwnedObjectDefinition) {
        self.ownership.insert(definition);
    }

    fn apply_alter_owner(mut self, alteration: &AlterOwner) -> Result<Self, AnalysisError> {
        if let Some(identity) = alteration.applied_identity() {
            if let OwnershipIdentity::Legacy(key) = identity
                && key.kind() == ObjectKind::EVENT_TRIGGER
                && self
                    .event_triggers
                    .change_owner(key.name().name().as_str(), alteration.owner())
            {
                return Ok(self);
            }
            let definition = OwnedObjectDefinition::new(identity, Some(alteration.owner()));
            self.ownership.insert(&definition);
        }
        Ok(self)
    }

    fn apply_object_privileges(
        self,
        _change: &ObjectPrivilegeChange,
    ) -> Result<Self, AnalysisError> {
        Ok(self)
    }
}

impl crate::context::ObjectInfoWrite for TestParseContext {
    fn apply_comment(self, _comment: &Comment) -> Result<Self, AnalysisError> {
        todo!()
    }
}

impl crate::context::SchemaInfoWrite for TestParseContext {
    fn apply_create_schema(self, _create_schema: &CreateSchema) -> Result<Self, AnalysisError> {
        todo!()
    }

    fn apply_rename_schema(self, _statement: &RenameSchema) -> Result<Self, AnalysisError> {
        Ok(self)
    }

    fn apply_drop_schema(self, _statement: &DropSchema) -> Result<Self, AnalysisError> {
        todo!()
    }
}
