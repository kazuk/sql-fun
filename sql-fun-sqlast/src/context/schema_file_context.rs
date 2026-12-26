mod cast_info;
#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod column_attribute_tests;
mod column_rename;
#[cfg(test)]
mod column_rename_tests;
mod conversion_info;
#[cfg(test)]
mod creation_tests;
mod dependency;
mod event_trigger_info;
mod foreign_data_info;
mod foreign_table_info;
mod func_info;
mod index_info;
mod language_info;
pub(super) mod layered_map;
#[cfg(test)]
mod name_identity_tests;
mod object_info;
mod ownership;
#[cfg(test)]
mod replica_identity_tests;
#[cfg(test)]
mod row_security_tests;
mod schema_rename;
mod sequence_info;
mod table_info;
mod table_rename;
#[cfg(test)]
mod table_rename_tests;
mod text_search_configuration_info;
mod text_search_dictionary_info;
mod text_search_parser_info;
mod text_search_template_info;
mod transform_info;
mod type_info;
mod view_info;

pub(crate) use self::dependency::{
    DependentOperator, DependentOperatorClass, DependentOperatorFamily, IndexRenameTargetUpdate,
    OwnedIndex, table_dependency_targets,
};
pub(super) use self::type_info::TypeDeletion;

use self::{
    cast_info::DependentCast,
    dependency::{DependentAccessMethod, DependentOperatorFamilySortMembers},
};
#[cfg(test)]
use crate::sem::{CastDefinition, OperatorKind};
use crate::{
    AstAndContextPair, ParsedSchemaDump, StringSpan, TrieMap,
    ast::{Dialect, ObjectKind},
    catalog_objects::{
        Cast, ForeignTable, Function, Index, Operator, Schema, Sequence, Table, View,
    },
    context::{
        BaseParseContext, ConflictInfoRead, CursorBindings, DiagnosticContext, ExtensionInfoRead,
        ForeignTableInfoRead, FrozenBaseContext, GetSourcePathWithSpanOpt, IndexInfoRead,
        InternalTriggerGenerator, InternalTriggerIdentity, InternalTriggerRole, MappingCatalog,
        MutSourcePathWithSpan, NamedCatalogKind, OperatorFamilyInfoRead, OperatorInfoRead,
        OperatorRegistration, OperatorSignatureVisitor, OwnershipInfoRead, ParameterTypeHints,
        ParseContext, RuleInfoRead, RuleInfoWrite, SearchPathRead, ServerCatalog,
        SourceAccessService, TableInfoRead, TriggerInfoRead, TriggerInventoryMember,
        TriggerInventoryScope, TypeInfoRead, ViewInfoRead, WrapperCatalog,
        dependency::{
            DependencyIdentity, DependencyKind, DependencyLayer, DependencyRegistration,
            DependencyRemovalSource, OperatorFamilySortIdentity,
        },
        operator_family_info::RegistrationIndex,
        ownership::{ConfiguredRoles, OwnershipCatalog},
        trigger_info::DependentTrigger,
    },
    names::{FullName, OperatorName, SchemaName, TableName as NamesTableName},
    sem::{
        AccessMethodDefinition, ActivationIdentity, ActivationMode, AlterIndex, AlterOperator,
        AlterOwner, AnalysisError, AnalysisProblem, AnalysisState, CascadeRemoval, CascadeTarget,
        CatalogNameLookup, CollationDefinition, Comment, ConflictArbiterInference, CreateCast,
        CreateExtension, CreateIndex, CreateOperator, CreateRule, CreateSchema, CreateTrigger,
        CursorInfo, DatabaseCollation, DropCast, DropCollation, DropExtension, DropIndex,
        DropOperator, DropOperatorClass, DropOperatorFamily, DropSchema, ExtensionMembershipChange,
        ImplicitChange, IndexId, InsertConflict, Kind, LanguageDefinition, ObjectPrivilegeChange,
        OperatorClassDefinition, OperatorFamily, OperatorFamilyKey, OperatorIdentity,
        OperatorLinks, OverloadVariant as SemOverloadVariant, OwnedObjectDefinition,
        OwnershipIdentity, ParameterConstraints, RenameSchema, Role, RoleMembershipDeclaration,
        RuleIdentity, SemAst, SemScalarExpr, SourceFileHandle, SourcePathWithSpan, TableId,
        TextSearchConfigurationDefinition, TextSearchDictionaryDefinition,
        TextSearchParserDefinition, TextSearchTemplateDefinition, TriggerIdentity, TypeReference,
        TypeReferences, VariableSet, ViewDeleteSupport, ViewId, ViewInsertSupport,
        ViewMergeSupport, ViewUpdateSupport, infer_from_catalog,
        lookup_collation as conflict_masters_lookup_collation,
        lookup_operator_class as conflict_masters_lookup_operator_class,
        problem::{CreationProblem, TriggerProblem},
    },
};

use self::{
    layered_map::{
        EventTriggerCatalog, LanguageCatalog, LargeObjectCatalog, LayeredCatalogMap, RuleCatalog,
        TransformCatalog, TriggerCatalog, routine_catalog::RoutineCatalog,
    },
    table_info::TableDefinitionCollection,
};
use crate::context::type_info::{GeneratedArrayNames, TypeMap};
use ::sql_fun_core::SqlFunArgs;
use std::{path::Path, sync::Arc};

/// A derived ALTER layer shares the current catalog only during validation.
/// Writing the parent while a child still observes it violates that boundary.
#[derive(Debug)]
struct WritableCatalog(Arc<SchemaCatalog>);

impl WritableCatalog {
    fn new(catalog: SchemaCatalog) -> Self {
        Self(Arc::new(catalog))
    }

    fn shared_base(&self) -> FrozenBaseContext {
        FrozenBaseContext::from_shared(self.0.clone())
    }
}

impl std::ops::Deref for WritableCatalog {
    type Target = SchemaCatalog;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for WritableCatalog {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::get_mut(&mut self.0).expect("ALTER validation must release the parent before writing")
    }
}

/// Mutable schema layer built over an immutable base.
///
/// Definitions and search-path changes belong to this layer. Consuming it with
/// [`ParseContext::freeze`] shares the completed catalog and discards diagnostic
/// rendering state. Schema-file loaders retain problems on their parsed result.
#[derive(Debug)]
pub struct SchemaFileContext {
    inner: Box<SchemaFileContextInner>,
}

#[derive(Debug)]
struct SchemaFileContextInner {
    // Remains local even when a nested CREATE SCHEMA freezes a catalog layer.
    project_metadata: Option<Box<::sql_fun_core::SqlFunMetadata>>,
    lint_configuration: ::sql_fun_core::LintConfigurations,
    catalog: WritableCatalog,
    active_extension: Option<String>,
    builtin_snapshot: bool,
    statement_span: StringSpan,
    source_access_service: Option<Box<dyn SourceAccessService>>,
    diagnostic_source: Option<String>,
    presentations: Vec<Option<::sql_fun_core::DiagnosticPresentation>>,
    problems: Vec<AnalysisProblem>,
    cursors: CursorBindings,
    analysis_state: AnalysisState,
    parameter_constraints: ParameterConstraints,
    parameter_type_hints: ParameterTypeHints,
}

// A local None masks an inherited definition. Inserting a new definition replaces the mask.
#[derive(Clone, Debug, Default)]
struct LocalCollations {
    entries: std::collections::HashMap<FullName, Option<CollationDefinition>>,
}

impl LocalCollations {
    fn install(&mut self, definition: &CollationDefinition) {
        self.entries
            .insert(definition.qualified_name(), Some(definition.clone()));
    }
    fn remove(&mut self, name: &FullName) {
        self.entries.insert(name.clone(), None);
    }
    fn lookup<'a>(
        &'a self,
        name: &FullName,
        base: &'a FrozenBaseContext,
    ) -> Option<&'a CollationDefinition> {
        match self.entries.get(name) {
            Some(local) => local.as_ref(),
            None => base.collation_definition(name),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct SchemaCatalog {
    dependencies: std::sync::Arc<DependencyLayer>,
    renamed_relations: std::collections::HashSet<FullName>,
    rules: RuleCatalog,
    ownership: OwnershipCatalog,
    large_objects: LargeObjectCatalog,
    languages: LanguageCatalog,
    event_triggers: EventTriggerCatalog,
    foreign_data_wrappers: WrapperCatalog,
    foreign_tables: LayeredCatalogMap<FullName, ForeignTable>,
    foreign_servers: ServerCatalog,
    user_mappings: MappingCatalog,
    configured_roles: ConfiguredRoles,
    base: FrozenBaseContext,
    access_methods: std::collections::HashMap<String, Option<AccessMethodDefinition>>,
    conversions: conversion_info::ConversionLayer,
    text_search_parsers: std::collections::HashMap<FullName, Option<TextSearchParserDefinition>>,
    text_search_templates:
        std::collections::HashMap<FullName, Option<TextSearchTemplateDefinition>>,
    text_search_configurations:
        std::collections::HashMap<FullName, Option<TextSearchConfigurationDefinition>>,
    text_search_dictionaries:
        std::collections::HashMap<FullName, Option<TextSearchDictionaryDefinition>>,
    operator_classes: Vec<(FullName, OperatorClassDefinition)>,
    removed_operator_classes: std::collections::HashSet<(FullName, String)>,
    registration_index: RegistrationIndex,
    operator_families: std::collections::HashMap<OperatorFamilyKey, Option<OperatorFamily>>,
    internal_modes: std::collections::HashMap<InternalTriggerIdentity, ActivationMode>,
    removed_generators: std::collections::HashSet<InternalTriggerGenerator>,
    triggers: TriggerCatalog,
    args: SqlFunArgs,
    metadata: ::sql_fun_core::SqlFunMetadata,
    search_path: Vec<SchemaName>,
    types: TypeMap,
    generated_arrays: GeneratedArrayNames,
    tables: TableDefinitionCollection,
    functions: RoutineCatalog,
    function_view_rows: std::collections::HashMap<(FullName, SemOverloadVariant), bool>,
    extensions: TrieMap<CreateExtension>,
    collations: LocalCollations,
    dropped_extensions: std::collections::HashSet<String>,
    installed_extensions: std::collections::HashMap<String, Option<String>>,
    extension_memberships:
        std::collections::HashMap<OwnershipIdentity, Vec<ExtensionMembershipChange>>,
    variables: TrieMap<SemScalarExpr>,
    schemas: TrieMap<Option<Schema>>,
    sequences: LayeredCatalogMap<FullName, Sequence>,
    // Compound targets (signatures, columns, casts) use checked SQL target spelling.
    schema_comments: TrieMap<Option<String>>,
    comments: TrieMap<(ObjectKind, String)>,
    views: LayeredCatalogMap<FullName, View>,
    materialized_spaces: indexmap::IndexMap<FullName, Option<String>>,
    transforms: TransformCatalog,
    casts: std::collections::HashMap<
        TypeReference,
        std::collections::HashMap<TypeReference, Option<Cast>>,
    >,
    binary_operators: TrieMap<Operator>,
    operator_links: std::collections::HashMap<OperatorIdentity, Option<OperatorLinks>>,
    left_unary_operators: TrieMap<Operator>,
    right_unary_operators: TrieMap<Operator>,
    indexes: LayeredCatalogMap<FullName, Index>,
    objects: TrieMap<Kind>,
    sql_source_file: SourceFileHandle,
    source: Option<SourcePathWithSpan>,
}

impl SchemaFileContext {
    /// Supply immutable declarations for project lints.
    pub fn set_lint_configuration(&mut self, configuration: &::sql_fun_core::LintConfigurations) {
        self.inner.lint_configuration = configuration.clone();
    }

    /// Create a context with explicit current-analysis configuration.
    ///
    /// The frozen base supplies catalog data only. Its retained configuration is
    /// historical evidence and is neither inherited nor reconciled with these inputs.
    ///
    /// The effective SQL search path continues the catalog layer chain (including
    /// prior SQL `SET` statements), independently of configuration ownership.
    /// The initial search path is copied from the supplied base. Later changes
    /// to this context's search path leave the base unchanged.
    /// A mutable builder cannot be supplied as the base, even by reference:
    ///
    /// ```compile_fail
    /// use std::path::Path;
    /// use ::sql_fun_sqlast::context::SchemaFileContext;
    ///
    /// fn mutable_base(builder: SchemaFileContext, args: &::sql_fun_core::SqlFunArgs, metadata: &::sql_fun_core::SqlFunMetadata) {
    ///     let _next = SchemaFileContext::new(Path::new("schema.sql"), &builder, args, metadata);
    /// }
    /// ```
    pub fn new(
        sql_source_path: &Path,
        base: &FrozenBaseContext,
        args: &SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
    ) -> Self {
        Self::from_source(SourceFileHandle::new(sql_source_path), base, args, metadata)
    }

    fn from_source(
        source: SourceFileHandle,
        base: &FrozenBaseContext,
        args: &SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
    ) -> Self {
        Self {
            inner: Box::new(SchemaFileContextInner {
                project_metadata: None,
                catalog: WritableCatalog::new(SchemaCatalog::new(source, base, args, metadata)),
                lint_configuration: Default::default(),
                statement_span: StringSpan::default(),
                active_extension: None,
                builtin_snapshot: false,
                source_access_service: None,
                diagnostic_source: None,
                presentations: Vec::new(),
                problems: Vec::new(),
                cursors: CursorBindings::default(),
                analysis_state: AnalysisState::default(),
                parameter_constraints: ParameterConstraints::default(),
                parameter_type_hints: Default::default(),
            }),
        }
    }
}

impl SchemaCatalog {
    fn new(
        sql_source_file: SourceFileHandle,
        base: &FrozenBaseContext,
        args: &SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
    ) -> Self {
        Self {
            dependencies: Default::default(),
            renamed_relations: std::collections::HashSet::new(),
            rules: RuleCatalog::new(base),
            ownership: Default::default(),
            large_objects: LargeObjectCatalog::new(base),
            languages: LanguageCatalog::new(base),
            event_triggers: EventTriggerCatalog::new(base),
            foreign_data_wrappers: WrapperCatalog::new(base),
            foreign_tables: LayeredCatalogMap::new(base),
            foreign_servers: ServerCatalog::new(base),
            user_mappings: MappingCatalog::new(base),
            configured_roles: metadata.into(),
            base: base.clone(),
            access_methods: Default::default(),
            conversions: conversion_info::ConversionLayer::default(),
            text_search_templates: Default::default(),
            text_search_parsers: Default::default(),
            text_search_configurations: Default::default(),
            text_search_dictionaries: Default::default(),
            operator_classes: Default::default(),
            removed_operator_classes: Default::default(),
            registration_index: Default::default(),
            operator_families: Default::default(),
            internal_modes: Default::default(),
            removed_generators: Default::default(),
            triggers: TriggerCatalog::new(base),
            args: args.clone(),
            metadata: metadata.clone(),
            search_path: base.get_search_path().to_vec(),
            sql_source_file,
            types: TypeMap::new(base),
            generated_arrays: Default::default(),
            tables: TableDefinitionCollection::new(base),
            functions: RoutineCatalog::new(base),
            function_view_rows: std::collections::HashMap::default(),
            extensions: TrieMap::default(),
            collations: LocalCollations::default(),
            dropped_extensions: std::collections::HashSet::new(),
            installed_extensions: std::collections::HashMap::new(),
            extension_memberships: std::collections::HashMap::new(),
            variables: TrieMap::default(),
            schemas: TrieMap::default(),
            sequences: LayeredCatalogMap::new(base),
            schema_comments: TrieMap::default(),
            comments: TrieMap::default(),
            views: LayeredCatalogMap::new(base),
            materialized_spaces: Default::default(),
            transforms: TransformCatalog::new(base),
            casts: Default::default(),
            binary_operators: TrieMap::default(),
            operator_links: Default::default(),
            left_unary_operators: TrieMap::default(),
            right_unary_operators: TrieMap::default(),
            indexes: LayeredCatalogMap::new(base),
            objects: TrieMap::default(),
            source: None,
        }
    }
}

#[cfg(test)]
mod test_schema_file_context {
    use crate::{
        context::ParseContext,
        test_helpers::{TestParseContext, schema_layer, test_context},
    };
    use std::path::Path;

    #[rstest::rstest]
    fn test_new(test_context: TestParseContext) {
        let path = Path::new("hoge.sql");
        let _context = schema_layer(path, &test_context.freeze());
    }
}

impl SchemaFileContext {
    /// Recoverable problems collected by this layer, in reporting order.
    ///
    /// Collection does not access a terminal, theme, or source file.
    pub fn problems(&self) -> &[AnalysisProblem] {
        &self.inner.problems
    }

    #[cfg(test)]
    pub(crate) fn discard_diagnostics(&mut self) -> Vec<AnalysisProblem> {
        self.inner.presentations.clear();
        std::mem::take(&mut self.inner.problems)
    }

    pub(super) fn catalog(&self) -> &SchemaCatalog {
        &self.inner.catalog
    }

    /// Retained diagnostic presentations aligned with problems.
    #[must_use]
    pub fn diagnostic_presentations(&self) -> &[Option<::sql_fun_core::DiagnosticPresentation>] {
        &self.inner.presentations
    }

    /// Clear per-statement findings and analysis bookkeeping before reusing this context.
    pub fn clear_statement_analysis(&mut self) {
        self.inner.problems.clear();
        self.inner.presentations.clear();
        self.inner.analysis_state = AnalysisState::default();
    }

    /// Retain the explicitly analyzed statement for diagnostic presentation.
    pub fn set_diagnostic_source(&mut self, source: &str) {
        self.inner.diagnostic_source = Some(source.to_owned());
    }

    pub(crate) fn set_project_metadata(&mut self, metadata: &::sql_fun_core::SqlFunMetadata) {
        self.inner.project_metadata = Some(Box::new(metadata.clone()));
    }

    pub(super) fn project_metadata(&self) -> Option<&::sql_fun_core::SqlFunMetadata> {
        self.inner.project_metadata.as_deref()
    }

    pub(crate) fn into_parsed(mut self, sem_results: Vec<SemAst>) -> ParsedSchemaDump {
        let problems = std::mem::take(&mut self.inner.problems);
        let presentations = std::mem::take(&mut self.inner.presentations);
        ParsedSchemaDump::new(sem_results, self.freeze(), problems, presentations)
    }

    /// apply index from constraint
    pub fn apply_implicit_change(
        self,
        implicit_change: ImplicitChange,
    ) -> Result<Self, AnalysisError> {
        match implicit_change {
            ImplicitChange::CreateIndex(create_index) => self.apply_create_index(&create_index),
        }
    }
}

impl GetSourcePathWithSpanOpt for SchemaCatalog {
    fn get_source_path_with_span(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
}

impl MutSourcePathWithSpan for SchemaFileContext {
    fn set_source_path_with_span(&mut self, value: &SourcePathWithSpan) {
        self.inner.catalog.source = Some(value.clone())
    }
}

impl SchemaCatalog {
    fn owned_indexes(
        &self,
        targets: impl Iterator<Item = DependencyIdentity>,
        matches: impl Fn(&Index) -> bool,
    ) -> Vec<&Index> {
        let mut seen = std::collections::HashSet::new();
        let mut indexes = Vec::new();
        for target in targets {
            for edge in self.registered_dependents(&target) {
                if let DependencyIdentity::Index(id) = edge.dependent()
                    && edge.kind() == DependencyKind::Owned
                    && seen.insert(*id)
                    && let Some(index) = self.get_index_by_id(*id)
                    && matches(index)
                {
                    indexes.push(index);
                }
            }
        }
        indexes
    }
}

impl IndexInfoRead for SchemaCatalog {
    fn indexes_for_relation(&self, relation: &FullName) -> Vec<&Index> {
        if let Some(view) = self.get_view_impl(relation) {
            return self.indexes_for_view(view.id());
        }
        if let Some(table) = self.get_table_impl(relation) {
            return self.indexes_for_table_id(table.id());
        }
        Vec::new()
    }

    fn indexes_for_table_id(&self, id: TableId) -> Vec<&Index> {
        let Some((_, table)) = self.get_table_by_id(id) else {
            return Vec::new();
        };
        let columns = table
            .dependency_column_names()
            .map(|name| DependencyIdentity::TableColumn(id, name));
        self.owned_indexes(
            std::iter::once(DependencyIdentity::Table(id)).chain(columns),
            |index| index.target().table_id() == Some(id),
        )
    }

    fn indexes_for_view(&self, id: ViewId) -> Vec<&Index> {
        let Some((_, view)) = self.get_view_by_id(id) else {
            return Vec::new();
        };
        self.owned_indexes(
            std::iter::once(DependencyIdentity::View(id)).chain(view.column_dependencies()),
            |index| index.target().view_id() == Some(id),
        )
    }

    fn index_name_by_id(&self, id: IndexId) -> Option<&FullName> {
        Some(self.indexes.by_id(id)?.0)
    }

    fn get_index_by_id(&self, id: IndexId) -> Option<&Index> {
        Some(self.indexes.by_id(id)?.1)
    }

    fn get_index_impl(&self, index_name: &FullName) -> Option<&Index> {
        self.indexes.get(index_name)
    }
}

#[cfg(test)]
mod test_index_lookup {
    use crate::{
        context::{BaseParseContext, IndexInfoRead, ParseContext},
        names::{FullName, SchemaName as NamesSchemaName},
        test_helpers::{apply_index, index, index_layers_layer as layer, schema_layer},
    };

    #[test]
    fn inherited_constraint_index_follows_owner_across_schemas() -> testresult::TestResult {
        use crate::{
            context::{TableInfoRead, dependency::DependencyIdentity},
            test_helpers,
            test_helpers::{apply, schema_creation_child as child},
        };

        let parent = apply(
            test_helpers::serial_context(),
            "CREATE SCHEMA dst;
             CREATE TABLE public.items(id integer CONSTRAINT items_pk PRIMARY KEY);",
        )?
        .freeze();
        let old = FullName::with_schema("public", "items_pk");
        let new = FullName::with_schema("dst", "items_pk");
        let index = parent.get_index_impl(&old).unwrap();
        let id = index.id();
        let owner = index.target().table_id().unwrap();
        let moved = apply(
            child(parent.clone()),
            "ALTER TABLE public.items SET SCHEMA dst;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(
            moved.get_table_by_id(owner).unwrap().0,
            &FullName::with_schema("dst", "items")
        );
        assert_eq!(moved.index_name_by_id(id), Some(&new));
        assert!(moved.get_index_impl(&old).is_none());
        assert_eq!(moved.get_index_impl(&new).unwrap().id(), id);
        let indexes = moved.indexes_for_table_id(owner);
        assert_eq!(indexes.len(), 1);
        assert_eq!(indexes[0].id(), id);
        let dependent = DependencyIdentity::Index(id);
        assert_eq!(
            moved.dependency_targets(&dependent),
            parent.dependency_targets(&dependent)
        );
        assert_eq!(parent.index_name_by_id(id), Some(&old));
        assert!(parent.get_index_impl(&new).is_none());
        Ok(())
    }

    #[rstest::rstest]
    #[case::first(&["a", "b"], None, Some("a"))]
    #[case::reversed(&["b", "a"], None, Some("b"))]
    #[case::qualified(&["b"], Some("a"), Some("a"))]
    #[case::empty(&[], None, None)]
    #[case::missing(&["a", "b"], Some("missing"), None)]
    fn lookup_uses_identity_and_search_path(
        #[case] path: &[&str],
        #[case] qualifier: Option<&str>,
        #[case] expected: Option<&str>,
    ) -> testresult::TestResult {
        let context = layer(
            path,
            &[index("a", "items", "idx"), index("b", "items", "idx")],
        )?;
        let name = qualifier.map_or_else(
            || FullName::from_local_name("idx"),
            |schema| FullName::with_schema(schema, "idx"),
        );
        let expected = expected.map(|schema| FullName::with_schema(schema, "idx"));
        assert_eq!(
            context.get_index(&name).map(|index| index.name()),
            expected.as_ref()
        );
        assert!(
            context
                .get_index_impl(&FullName::from_local_name("idx"))
                .is_none()
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::implicit(&["a"], "pg_catalog")]
    #[case::explicit_last(&["a", "pg_catalog"], "a")]
    fn index_lookup_reuses_catalog_precedence(
        #[case] path: &[&str],
        #[case] expected: &str,
    ) -> testresult::TestResult {
        let context = layer(
            path,
            &[
                index("pg_catalog", "system", "idx"),
                index("a", "items", "idx"),
            ],
        )?;
        assert_eq!(
            context
                .get_index(&FullName::from_local_name("idx"))
                .expect("index")
                .name(),
            &FullName::with_schema(expected, "idx")
        );
        Ok(())
    }

    #[test]
    fn frozen_parent_is_searched_per_qualified_candidate() -> testresult::TestResult {
        use std::path::Path;
        let parent = layer(&["b", "a"], &[index("a", "parent", "idx")])?.freeze();
        let mut child = schema_layer(Path::new("child.sql"), &parent);
        child.set_search_path(&[NamesSchemaName::from("a"), NamesSchemaName::from("b")]);
        child = apply_index(child, &index("b", "child", "idx"))?;
        assert_eq!(
            child
                .get_index(&FullName::from_local_name("idx"))
                .unwrap()
                .name(),
            &FullName::with_schema("a", "idx")
        );
        let local = index("a", "replacement", "idx");
        child = child.apply_create_index(&local)?;
        // A rejected duplicate must continue reading the shared parent definition.
        assert_eq!(child.problems().len(), 1);
        assert!(std::ptr::eq(
            child.get_index(local.name()).unwrap(),
            parent.get_index_impl(local.name()).unwrap()
        ));
        assert!(
            child
                .get_index(&FullName::from_local_name("absent"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn sqlite_qualified_catalog_identities_coexist() -> testresult::TestResult {
        let context = layer(
            &["main", "aux"],
            &[index("main", "items", "idx"), index("aux", "items", "idx")],
        )?;
        assert!(
            context
                .get_index_impl(&FullName::with_schema("main", "idx"))
                .is_some()
        );
        assert!(
            context
                .get_index_impl(&FullName::with_schema("aux", "idx"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn quoted_names_do_not_alias_or_shadow_other_indexes() -> testresult::TestResult {
        use crate::{
            context::{IndexInfoRead, ParseContext},
            names::{FullName, TableName},
        };
        let left = index("a.b", "parent_table", "c");
        let right = index("a", "other_table", "b.c");
        let parent = layer(&["a.b", "a"], std::slice::from_ref(&left))?.freeze();
        let child = schema_layer(std::path::Path::new("child.sql"), &parent);
        let child = apply_index(child, &right)?;
        assert_eq!(
            child
                .get_index(&FullName::from_local_name("c"))
                .expect("search-path parent index")
                .name(),
            left.name()
        );
        assert_eq!(
            child
                .get_index(&FullName::from_local_name("b.c"))
                .expect("search-path child index")
                .name(),
            right.name()
        );
        assert_eq!(
            child
                .get_index_impl(left.name())
                .expect("parent index")
                .name(),
            left.name()
        );
        assert_eq!(
            child
                .get_index_impl(right.name())
                .expect("child index")
                .name(),
            right.name()
        );
        let table = TableName::from(FullName::with_schema("a.b", "parent_table"));
        assert_eq!(child.indexes_for_table(&table).len(), 1);
        let replacement = index("a.b", "replacement_table", "c");
        let frozen = child.apply_create_index(&replacement)?.freeze();
        assert_eq!(frozen.indexes_for_table(&table).len(), 1);
        assert_eq!(
            frozen
                .get_index_impl(right.name())
                .expect("other index")
                .name(),
            right.name()
        );
        Ok(())
    }
}

impl SchemaFileContext {
    pub(crate) fn apply_operator_family_removal(
        &mut self,
        family: &OperatorFamily,
        classes: &[FullName],
    ) {
        for name in classes {
            self.inner
                .catalog
                .remove_operator_class(name, family.key().method());
        }
        self.inner.catalog.store_operator_family(family);
    }

    pub(crate) fn remove_operator(
        &mut self,
        identity: &OperatorIdentity,
    ) -> Result<(), AnalysisError> {
        let Some(mut definition) = self
            .get_operator_op(identity.name(), identity.binary(), true)
            .cloned()
        else {
            return AnalysisError::raise_unexpected_input("resolved operator missing from catalog");
        };
        identity.remove_from(&mut definition);
        let definitions = if identity.binary() {
            &mut self.inner.catalog.binary_operators
        } else {
            &mut self.inner.catalog.right_unary_operators
        };
        definitions.insert(&identity.name().to_name_string(), definition);
        if let Some(links) = self.inner.catalog.operator_links(identity).cloned() {
            for related in [links.target(true), links.target(false)]
                .into_iter()
                .flatten()
            {
                if let Some(reciprocal) = self.inner.catalog.operator_links(related).cloned() {
                    self.inner
                        .catalog
                        .operator_links
                        .insert(related.clone(), Some(reciprocal.without_target(identity)));
                }
            }
        }
        self.inner
            .catalog
            .operator_links
            .insert(identity.clone(), None);
        if let Some(member) = identity.extension_member()
            && let Some(extension) = self.extension_membership(&member)
        {
            let change = ExtensionMembershipChange::removed(
                extension,
                &member,
                self.inner.catalog.source.as_ref(),
            );
            self.inner.catalog.apply_extension_membership(&change);
        }
        self.inner
            .catalog
            .clear_dependency_sources(&DependencyIdentity::operator(identity));
        Ok(())
    }
}

impl SchemaCatalog {
    fn update_operator_dependent(
        &mut self,
        identity: &OperatorIdentity,
        target: &CascadeTarget,
        removal: Option<&dyn CascadeRemoval>,
    ) {
        // Protected builtin overloads cannot participate in a drop.
        if self.operator_is_system_required(identity) {
            return;
        }
        let definitions = if identity.binary() {
            &mut self.binary_operators
        } else {
            &mut self.right_unary_operators
        };
        let key = identity.name().to_name_string();
        // Write the effective overloads into this layer before changing one.
        if definitions.get(&key).is_none() {
            let Some(inherited) =
                self.base
                    .get_operator_op(identity.name(), identity.binary(), true)
            else {
                return;
            };
            if identity.dependents(inherited).is_none() {
                return;
            }
            definitions.insert(&key, inherited.clone());
        }
        if let Some(definition) = definitions.get_mut(&key) {
            identity.update_dependent(definition, target, removal);
        }
    }
}

impl OperatorInfoRead for SchemaCatalog {
    fn operator_is_system_required(&self, identity: &OperatorIdentity) -> bool {
        self.base.operator_is_system_required(identity)
    }

    fn operator_links(&self, identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        if let Some(links) = self.operator_links.get(identity) {
            links.as_ref()
        } else {
            self.base.operator_links(identity)
        }
    }

    fn operator_result_is_not_null(&self, name: &OperatorName) -> Option<bool> {
        if !name.is_valid() || self.binary_operators.get(&name.to_name_string()).is_some() {
            None
        } else {
            self.base.operator_result_is_not_null(name)
        }
    }

    fn get_operator_op(
        &self,
        name: &OperatorName,
        has_left: bool,
        has_right: bool,
    ) -> Option<&Operator> {
        if !name.is_valid() {
            return None;
        }

        let name_str = &name.to_name_string();
        let Some(ope) = (match (has_left, has_right) {
            (true, true) => self.binary_operators.get(name_str),
            (true, false) => self.left_unary_operators.get(name_str),
            (false, true) => self.right_unary_operators.get(name_str),
            _ => panic!("accessing no-param operator"),
        }) else {
            return self.base.get_operator_op(name, has_left, has_right);
        };
        if ope.is_empty() { None } else { Some(ope) }
    }
}

#[cfg(test)]
mod test_operator_layers {
    use crate::{context::BaseParseContext, names::OperatorName, sem::PgBuiltInType, test_helpers};

    #[rstest::rstest]
    #[case::binary(true, true)]
    #[case::left_unary(true, false)]
    #[case::right_unary(false, true)]
    fn local_operator_shadows_parent_while_other_names_fall_back(
        #[case] has_left: bool,
        #[case] has_right: bool,
    ) {
        let child = test_helpers::operator_layer(has_left, has_right);
        let local = child
            .get_operator(&OperatorName::new("+"), has_left, has_right)
            .expect("local operator");
        test_helpers::assert_returns(local, &PgBuiltInType::int8());
        let inherited = child
            .get_operator(&OperatorName::new("-"), has_left, has_right)
            .expect("inherited operator");
        test_helpers::assert_returns(inherited, &PgBuiltInType::int4());
    }
}

impl SearchPathRead for SchemaCatalog {
    fn get_default_schema(&self) -> Option<SchemaName> {
        self.search_path.first().cloned()
    }

    fn get_search_path(&self) -> &[SchemaName] {
        &self.search_path
    }
}

impl DiagnosticContext for SchemaFileContext {
    fn report_problem(&mut self, problem: AnalysisProblem) -> Result<(), AnalysisError> {
        let presentation = self.inner.diagnostic_source.as_deref().map(|source| {
            ::sql_fun_core::DiagnosticPresentation::new(
                &problem,
                source,
                self.metadata().sql_dialect(),
                self.inner.statement_span.offset(),
            )
        });
        self.inner.presentations.push(presentation);
        self.inner.problems.push(problem);
        Ok(())
    }
}

#[cfg(test)]
mod test_diagnostic_context {
    use crate::{
        StringSpan,
        context::{DiagnosticContext, ParseContext},
        names::FullName,
        sem::{AnalysisError, AnalysisProblem},
        test_helpers::{TestParseContext, schema_layer},
    };
    use std::path::Path;

    #[derive(Debug)]
    struct UnavailableSource;

    impl crate::context::SourceAccessService for UnavailableSource {
        fn get_source_span(
            &self,
            _args: &::sql_fun_core::SqlFunArgs,
            _path: &Path,
            _span: StringSpan,
        ) -> Result<String, AnalysisError> {
            panic!("diagnostic collection must not reopen the source")
        }
    }

    #[test]
    fn collects_problems_without_reporting_to_base() -> testresult::TestResult {
        let mut base = TestParseContext::default();
        base.reject_diagnostics_after(0);
        let base = base.freeze();
        let mut context = schema_layer(Path::new("schema.sql"), &base);
        context.set_source_file(Box::new(UnavailableSource));
        context.set_diagnostic_source("first second");
        let first = AnalysisProblem::function_not_found(
            &FullName::from_local_name("first"),
            &StringSpan::new(0, 5),
        );
        let second = AnalysisProblem::function_not_found(
            &FullName::from_local_name("second"),
            &StringSpan::new(6, 6),
        );

        context.report_problem(first)?;
        context.report_problem(second)?;

        assert_eq!(context.problems().len(), 2);
        let parsed = context.into_parsed(Vec::new());
        assert_eq!(parsed.problems().len(), 2);
        let presentations = parsed.diagnostic_presentations();
        assert_eq!(presentations.len(), 2);
        assert_eq!(presentations[0].as_ref().unwrap().source(), "first second");
        assert_eq!(presentations[1].as_ref().unwrap().source(), "first second");
        let descendant = schema_layer(Path::new("descendant.sql"), parsed.base_context());
        assert!(descendant.problems().is_empty());
        let sibling = schema_layer(Path::new("sibling.sql"), &base);
        assert!(sibling.problems().is_empty());
        Ok(())
    }
}

impl crate::context::RuleInfoRead for SchemaCatalog {
    fn rule_entry(&self, identity: &RuleIdentity) -> Option<Option<&CreateRule>> {
        self.rules.entry(&identity.clone().bind_in_catalog(self))
    }
    fn rule(&self, identity: &RuleIdentity) -> Option<&CreateRule> {
        let binding = identity.clone().bind_in_catalog(self);
        binding.current_target(self)?;
        self.rules.entry(&binding)?
    }
}
impl crate::context::RuleInfoWrite for SchemaFileContext {
    fn store_rule(&mut self, identity: &RuleIdentity, definition: Option<&CreateRule>) {
        if let Some(rule) = definition {
            let identity = identity.clone().bind_in_catalog(self);
            self.inner.catalog.rules.store(identity, rule);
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
        self.inner
            .catalog
            .clear_dependency_sources(&DependencyIdentity::Rule(Arc::new(identity.clone())));
        self.inner.catalog.rules.remove(&identity, source);
    }
    fn register_rule(mut self, rule: &CreateRule) -> Result<Self, AnalysisError> {
        let identity = rule.identity().clone().bind_in_catalog(&self);
        self.inner
            .catalog
            .register_rule_dependencies(&identity, rule)?;
        self.store_rule(&identity, Some(rule));
        Ok(self)
    }

    fn store_rule_view(&mut self, target: &FullName, view: &View) {
        self.inner.catalog.insert_view(target, view);
    }
}

impl SchemaCatalog {
    // Only the child may know an ID for a type named in the parent's artifact.
    fn parent_operand(&self, ty: &TypeReference) -> TypeReference {
        if let TypeReference::Bound(bound) = ty
            && self.base.type_name_impl(bound.id()).is_none()
            && let Some((name, _)) = self.types.declaration(bound.id())
        {
            return TypeReference::concrete_type_ref(name, bound.is_array());
        }
        ty.clone()
    }

    fn parent_operator(&self, operator: &OperatorIdentity) -> OperatorIdentity {
        let operands = operator.operands();
        OperatorIdentity::from_signature(
            operator.name().clone(),
            operands.left().map(|ty| self.parent_operand(ty)),
            self.parent_operand(operands.right()),
        )
    }
}

impl crate::context::OperatorFamilyInfoRead for SchemaCatalog {
    fn operator_registrations(&self, operator: &OperatorIdentity) -> Vec<OperatorRegistration<'_>> {
        let mut entries = self.registration_index.get(&self.types, operator);
        entries.extend(
            self.base
                .operator_registrations(&self.parent_operator(operator))
                .into_iter()
                .filter(|entry| !self.operator_families.contains_key(entry.family())),
        );
        entries
    }

    fn operator_classes(&self) -> Vec<&OperatorClassDefinition> {
        self.operator_classes
            .iter()
            .map(|(_, class)| class)
            .chain(self.base.operator_classes().into_iter().filter(|class| {
                !self
                    .removed_operator_classes
                    .contains(&(class.qualified_name(), class.access_method().to_owned()))
            }))
            .collect()
    }

    fn operator_class_for_family_type(
        &self,
        key: &OperatorFamilyKey,
        typ: &TypeReference,
    ) -> Option<&OperatorClassDefinition> {
        self.operator_classes()
            .into_iter()
            .filter(|class| {
                class.belongs_to(key) && self.same_catalog_type(&class.input_reference(), typ)
            })
            .min_by(|left, right| (left.name(), left.schema()).cmp(&(right.name(), right.schema())))
    }

    fn has_default_operator_class(&self, method: &str, typ: &TypeReference) -> bool {
        self.operator_classes().into_iter().any(|class| {
            class.default()
                && class.access_method() == method
                && self.same_catalog_type(&class.input_reference(), typ)
        })
    }

    fn operator_family(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        if let Some(family) = self.operator_families.get(key) {
            family.as_ref()
        } else {
            self.base.operator_family(key)
        }
    }
}

impl SchemaCatalog {
    fn remove_operator_class(&mut self, name: &FullName, method: &str) {
        self.operator_classes
            .retain(|(key, class)| class.access_method() != method || key != name);
        self.removed_operator_classes
            .insert((name.clone(), method.to_owned()));
        self.clear_dependency_sources(&DependencyIdentity::OperatorClass(
            name.clone(),
            method.to_owned(),
        ));
    }

    fn clear_operator_family_registrations(&mut self, key: &OperatorFamilyKey) {
        if let Some(Some(local)) = self.operator_families.get(key) {
            self.registration_index.remove(local);
        }
        let Some(previous) = self.operator_family(key) else {
            return;
        };
        let sort_families: std::collections::HashSet<_> =
            previous.sort_families().cloned().collect();
        let registrations = previous.removal_registrations();
        for sort_family in sort_families {
            self.unregister_dependency(
                &DependencyIdentity::OperatorFamily(sort_family.clone()),
                &DependencyIdentity::OperatorFamilySortMembers(Arc::new(
                    OperatorFamilySortIdentity::new(key, &sort_family),
                )),
            );
        }
        for registration in registrations {
            self.update_operator_dependent(registration.operator(), &registration.target(), None);
        }
    }

    fn store_operator_family(&mut self, family: &OperatorFamily) {
        self.clear_operator_family_registrations(family.key());
        self.registration_index.insert(family);
        let sort_families: std::collections::HashSet<_> = family.sort_families().collect();
        for sort_family in sort_families {
            if sort_family == family.key() {
                continue;
            }
            self.register_dependency(
                DependencyIdentity::OperatorFamily(sort_family.clone()),
                DependentOperatorFamilySortMembers::registration(OperatorFamilySortIdentity::new(
                    family.key(),
                    sort_family,
                )),
            );
        }
        for registration in family.removal_registrations() {
            self.update_operator_dependent(
                registration.operator(),
                &registration.target(),
                Some(&registration),
            );
        }
        self.operator_families
            .insert(family.key().clone(), Some(family.clone()));
    }
}

impl crate::context::OperatorFamilyInfoWrite for SchemaFileContext {
    fn publish_operator_class(
        mut self,
        class: &OperatorClassDefinition,
        family: &OperatorFamily,
    ) -> Self {
        let dependent = DependencyIdentity::OperatorClass(
            FullName::with_schema(class.schema(), class.name()),
            class.access_method().to_owned(),
        );
        let action = Arc::new(DependentOperatorClass::new(
            class.qualified_name(),
            class.access_method().to_owned(),
        ));
        let edge =
            DependencyRegistration::new(dependent.clone(), DependencyKind::Normal, action.clone());
        for reference in class.declared_type_references() {
            self.inner
                .catalog
                .register_type_action(reference, edge.clone());
        }
        self.inner
            .catalog
            .register_namespace(&class.qualified_name(), edge);
        self.register_dependency(
            DependencyIdentity::OperatorFamily(family.key().clone()),
            DependencyRegistration::new(dependent, DependencyKind::Owned, action),
        );
        self.record_extension_member(&OwnershipIdentity::with_access_method(
            ObjectKind::OPERATOR_CLASS,
            &class.qualified_name(),
            class.access_method(),
        ));
        self.inner
            .catalog
            .operator_classes
            .push((class.qualified_name(), class.clone()));
        self.publish_operator_family(family)
    }

    fn publish_operator_family(mut self, family: &OperatorFamily) -> Self {
        let key = family.key();
        let creating = self.operator_family(key).is_none();
        self.inner.catalog.store_operator_family(family);
        if creating {
            self.register_dependency(
                DependencyIdentity::AccessMethod(key.method().to_owned()),
                DependentOperatorFamily::registration(key, DependencyKind::Owned),
            );
            self.inner.catalog.register_namespace(
                key.name(),
                DependentOperatorFamily::registration(key, DependencyKind::Normal),
            );
            self.record_extension_member(&OwnershipIdentity::with_access_method(
                ObjectKind::OPERATOR_FAMILY,
                key.name(),
                key.method(),
            ));
        }
        self
    }
}

impl crate::context::AccessMethodInfoRead for SchemaCatalog {
    fn access_method_can_exclude(&self, name: &str) -> Option<bool> {
        match self.access_methods.get(name) {
            None => self.base.access_method_can_exclude(name),
            Some(Some(method)) if method.is_builtin() => self.base.access_method_can_exclude(name),
            Some(_) => None,
        }
    }

    fn access_method(&self, name: &str) -> Option<&AccessMethodDefinition> {
        if let Some(definition) = self.access_methods.get(name) {
            definition.as_ref()
        } else {
            self.base.access_method(name)
        }
    }
}

impl SchemaFileContext {
    // The PostgreSQL 15–19 extractor selects the seven methods with OIDs
    // below 16384. Each of those methods is system-required on these versions.
    pub(crate) fn enter_builtin_snapshot(&mut self) {
        self.inner.builtin_snapshot = true;
    }
}

impl crate::context::AccessMethodInfoWrite for SchemaFileContext {
    fn register_access_method(mut self, definition: &AccessMethodDefinition) -> Self {
        self.inner.catalog.access_methods.insert(
            definition.name().to_owned(),
            Some(
                definition
                    .clone()
                    .with_builtin_snapshot(self.inner.builtin_snapshot),
            ),
        );
        self.register_dependency(
            DependencyIdentity::opaque(definition.handler()),
            DependentAccessMethod::registration(definition.name(), DependencyKind::Normal),
        );
        self.record_named_extension_member(
            ObjectKind::ACCESS_METHOD,
            &FullName::from_local_name(definition.name()),
        );
        self
    }
}

#[cfg(test)]
mod test_handler_dependency {
    use crate::{
        context::{
            AccessMethodInfoRead, BaseParseContext,
            dependency::{DependencyIdentity, DependencyKind},
        },
        test_helpers::{apply, postgres},
    };

    #[test]
    fn exposes_written_components_without_binding_a_function() -> testresult::TestResult {
        let context =
            postgres(r#"CREATE ACCESS METHOD probe TYPE INDEX HANDLER public."Mixed.name";"#)?;
        let method = DependencyIdentity::AccessMethod("probe".into());
        let target = DependencyIdentity::opaque(&["public".into(), "Mixed.name".into()]);
        assert_eq!(
            context.dependency_targets(&method),
            std::slice::from_ref(&target)
        );
        assert_ne!(
            target,
            DependencyIdentity::opaque(&["public.Mixed.name".into()])
        );
        let edges = context.registered_dependents(&target);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].dependent(), &method);
        assert_eq!(edges[0].kind(), DependencyKind::Normal);
        let context = apply(
            context,
            r#"CREATE FUNCTION public."Mixed.name"() RETURNS integer LANGUAGE SQL AS 'SELECT 1';
            DROP FUNCTION public."Mixed.name"() RESTRICT;
            CREATE FUNCTION public."Mixed.name"() RETURNS integer LANGUAGE SQL AS 'SELECT 1';
            DROP FUNCTION public."Mixed.name"() CASCADE;"#,
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.access_method("probe").is_some());
        assert_eq!(context.dependency_targets(&method), &[target]);
        Ok(())
    }
}

impl SchemaCatalog {
    fn generated_inventory(&self, table: &Table, members: &mut Vec<TriggerInventoryMember>) {
        use self::InternalTriggerRole::{
            ActionDelete, ActionUpdate, CheckInsert, CheckUpdate, Recheck,
        };
        let owner = table.id();
        let mut add = |generator: &InternalTriggerGenerator, role| {
            let id = InternalTriggerIdentity::new(owner, generator, role);
            let mode = self.internal_trigger_mode(&id);
            members.push(TriggerInventoryMember::generated(id, mode));
        };
        let constraints = table
            .catalog_foreign_keys()
            .map(|(name, _)| InternalTriggerGenerator::constraint(owner, name));
        let inline = table
            .catalog_inline_foreign_keys()
            .filter_map(|key| key.dependency_identity(owner))
            .filter_map(|id| InternalTriggerGenerator::foreign_key(&id));
        for generator in constraints.chain(inline) {
            add(&generator, CheckInsert);
            add(&generator, CheckUpdate);
        }
        let indexes = self.indexes_for_table_id(owner);
        for generator in self.incoming_foreign_keys(owner, &indexes) {
            add(&generator, ActionDelete);
            add(&generator, ActionUpdate);
        }
        for index in indexes {
            if index.is_deferrable() {
                add(&InternalTriggerGenerator::index(index.id()), Recheck);
            }
        }
    }

    fn incoming_foreign_keys(
        &self,
        owner: TableId,
        indexes: &[&Index],
    ) -> Vec<InternalTriggerGenerator> {
        // Foreign keys depend on their supporting index, or directly on
        // the referenced table when there is no supporting index.
        let mut keys = Vec::new();
        let targets = indexes
            .iter()
            .map(|index| DependencyIdentity::Index(index.id()))
            .chain(std::iter::once(DependencyIdentity::Table(owner)));
        for target in targets {
            for edge in self.registered_dependents(&target) {
                if edge.kind() == DependencyKind::Normal
                    && let Some(key) = InternalTriggerGenerator::foreign_key(edge.dependent())
                {
                    keys.push(key);
                }
            }
        }
        keys
    }

    // A new constraint may reuse the same table and local name in a
    // later layer. Mask the previous modes even after a freeze.
    fn forget_internal_modes(&mut self, generator: &DependencyIdentity) {
        if let Some(key) = InternalTriggerGenerator::foreign_key(generator) {
            self.internal_modes.retain(|id, _| id.generator() != &key);
            self.removed_generators.insert(key);
        }
    }
}

#[cfg(test)]
mod generated_inventory {
    use crate::{
        context::{
            IndexInfoRead, ParseContext, TableInfoRead, TriggerInfoRead, TriggerInventoryMember,
            TriggerInventoryScope,
        },
        names::FullName,
        sem::{ActivationMode, Constraint, IndexStorageValue},
        test_helpers,
    };

    #[test]
    fn exclusion_suppressed() -> testresult::TestResult {
        use crate::{
            ast::{Dialect, StatementNode},
            context::{AlterTableApplicationError, TableInfoWrite},
        };
        let mut context = test_helpers::apply(
            test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?),
            "CREATE TABLE t(p integer,a integer) PARTITION BY RANGE(p);
         CREATE TABLE bad(p integer,a integer,CONSTRAINT rejected EXCLUDE(a WITH =)) PARTITION BY RANGE(p)")?;
        assert!(context.get_table_impl(&test_helpers::name("bad")).is_none());
        assert!(
            context
                .get_index_impl(&test_helpers::name("rejected"))
                .is_none()
        );
        let statement = test_helpers::public_analysis_statement(
            "ALTER TABLE t ADD CONSTRAINT ex EXCLUDE(a WITH =)",
            Dialect::postgres(),
        );
        let StatementNode::AlterRelation(syntax) = statement.node() else {
            panic!("ALTER TABLE")
        };
        let ast = test_helpers::analyze_alter(&mut context, syntax)?;
        assert_eq!(context.discard_diagnostics().len(), 2);
        assert!(matches!(
            context.apply_alter_table(ast.alter_table_statement().unwrap()),
            Err(AlterTableApplicationError::Rejected)
        ));
        assert!(context.get_index_impl(&test_helpers::name("ex")).is_none());
        assert!(
            context
                .get_table_impl(&test_helpers::name("t"))
                .unwrap()
                .constraint("ex")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn exclusion_collation() -> testresult::TestResult {
        use crate::context::{BaseParseContext, dependency::DependencyIdentity};
        let base = test_helpers::apply(
            test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?),
            "CREATE COLLATION public.c FROM pg_catalog.\"C\";
         CREATE TABLE t(a text, CONSTRAINT ex EXCLUDE (a COLLATE public.c WITH =));",
        )?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let name = test_helpers::name("ex");
        let index = DependencyIdentity::Index(base.get_index_impl(&name).unwrap().id());
        let collation = DependencyIdentity::collation(&test_helpers::name("c"));
        assert!(
            base.catalog()
                .dependency_targets(&index)
                .contains(&collation)
        );
        let restricted = test_helpers::apply(base, "DROP COLLATION public.c RESTRICT")?;
        assert!(!restricted.problems().is_empty());
        assert!(restricted.get_index_impl(&name).is_some());
        let removed = test_helpers::apply(restricted, "DROP COLLATION public.c CASCADE")?;
        assert!(removed.get_index_impl(&name).is_none());
        assert!(
            removed
                .get_table_impl(&test_helpers::name("t"))
                .unwrap()
                .constraint("ex")
                .is_none()
        );
        assert!(removed.catalog().dependency_targets(&index).is_empty());
        Ok(())
    }

    #[test]
    fn exclusion_operator() -> testresult::TestResult {
        use crate::context::{BaseParseContext, dependency::DependencyIdentity};
        let mut catalog =
            test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?);
        catalog.enter_builtin_snapshot();
        let catalog = test_helpers::apply(
            catalog,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler",
        )?;
        let base = test_helpers::apply(
            test_helpers::schema_creation_child(catalog.freeze()),
            "CREATE SCHEMA ops;
             CREATE OPERATOR ops.=== (LEFTARG=integer, RIGHTARG=integer,
                 FUNCTION=pg_catalog.int4eq, COMMUTATOR=OPERATOR(ops.===));
             CREATE OPERATOR CLASS custom_ops FOR TYPE integer USING btree AS
                 OPERATOR 3 ops.===, FUNCTION 1 pg_catalog.btint4cmp(integer,integer);
             CREATE TABLE t(a integer);
             ALTER TABLE t ADD CONSTRAINT ex EXCLUDE (a custom_ops WITH OPERATOR(ops.===));",
        )?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let name = test_helpers::name("ex");
        let index = DependencyIdentity::Index(base.get_index_impl(&name).unwrap().id());
        let class =
            DependencyIdentity::OperatorClass(test_helpers::name("custom_ops"), "btree".into());
        assert!(base.catalog().dependency_targets(&index).contains(&class));
        let base = base.freeze();
        let removed = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE t DROP CONSTRAINT ex",
        )?;
        assert!(removed.catalog().dependency_targets(&index).is_empty());
        assert!(
            removed
                .catalog()
                .registered_dependents(&class)
                .iter()
                .all(|edge| edge.dependent() != &index)
        );
        let extension = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "CREATE EXTENSION probe; ALTER EXTENSION probe ADD OPERATOR CLASS custom_ops USING btree; DROP EXTENSION probe CASCADE",
        )?;
        assert!(
            extension.get_index_impl(&name).is_none(),
            "{:?}",
            extension.problems()
        );
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(base),
            "ALTER SCHEMA ops RENAME TO moved",
        )?;
        let Some(Constraint::Exclusion(value)) = moved
            .get_table_impl(&test_helpers::name("t"))
            .unwrap()
            .constraint("ex")
        else {
            panic!("missing exclusion")
        };
        let op = value.operators().next().unwrap().identity().unwrap();
        assert!(op.name().to_name_string().contains("moved"));
        assert!(
            moved
                .catalog()
                .dependency_targets(&index)
                .contains(&DependencyIdentity::operator(op))
        );
        let restricted =
            test_helpers::apply(moved, "DROP OPERATOR moved.=== (integer,integer) RESTRICT")?;
        assert!(!restricted.problems().is_empty());
        assert!(restricted.get_index_impl(&name).is_some());
        let dropped = test_helpers::apply(
            restricted,
            "DROP OPERATOR moved.=== (integer,integer) CASCADE",
        )?;
        assert!(
            dropped.get_index_impl(&name).is_none(),
            "{:?}",
            dropped.problems()
        );
        Ok(())
    }

    #[test]
    fn exclusion_renames() -> testresult::TestResult {
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?),
            "CREATE TABLE t(a integer,CONSTRAINT occupied CHECK(a>0),CONSTRAINT ex EXCLUDE(a WITH =));
             ALTER TABLE t RENAME COLUMN a TO b;
             ALTER TABLE t RENAME TO u;
             ALTER INDEX ex SET (fillfactor=75);
             ALTER TABLE u RENAME CONSTRAINT ex TO occupied")?;
        let name = test_helpers::name("u");
        let table = child.get_table_impl(&name).unwrap();
        let Some(Constraint::Exclusion(value)) = table.constraint("ex") else {
            panic!("missing exclusion")
        };
        let current = value.current_index(&child).unwrap();
        assert_eq!(current.target().current_name(&child), Some(&name));
        assert_eq!(
            value.declared_index().target().current_name(&child),
            Some(&name)
        );
        assert_eq!(current.key_column_names().next().unwrap().as_str(), "b");
        assert_eq!(
            value
                .declared_index()
                .key_column_names()
                .next()
                .unwrap()
                .as_str(),
            "b"
        );
        assert!(current.storage_parameter("fillfactor").is_some());
        assert!(
            value
                .declared_index()
                .storage_parameter("fillfactor")
                .is_none()
        );
        assert!(table.constraint("occupied").is_some());
        assert!(
            child
                .get_index_impl(&test_helpers::name("occupied"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn exclusion_lifecycle() -> testresult::TestResult {
        let base = test_helpers::apply(test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?),
            "CREATE TABLE t(a integer, b integer, CONSTRAINT original EXCLUDE (a WITH =) DEFERRABLE INITIALLY DEFERRED);
             ALTER TABLE t DISABLE TRIGGER ALL",
        )?.freeze();
        let name = test_helpers::name("original");
        let index = base.get_index_impl(&name).expect("exclusion index");
        assert!(!index.is_unique());
        assert!(index.is_deferrable());
        let table = test_helpers::name("t");
        let Some(Constraint::Exclusion(value)) =
            base.get_table_impl(&table).unwrap().constraint("original")
        else {
            panic!("expected exclusion")
        };
        assert!(value.initially_deferred());
        assert_eq!(value.declared_index().id(), index.id());
        assert!(value.operators().all(|op| op.identity().is_some()));
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE t RENAME CONSTRAINT original TO intermediate;
             ALTER INDEX intermediate RENAME TO renamed",
        )?;
        assert!(child.get_index_impl(&name).is_none());
        let renamed = test_helpers::name("renamed");
        assert_eq!(child.get_index_impl(&renamed).unwrap().id(), index.id());
        assert_modes(&child, "t", 1, ActivationMode::Disabled);
        let child = test_helpers::apply(
            child,
            "CREATE INDEX occupied ON t(b);
             ALTER TABLE t RENAME CONSTRAINT renamed TO occupied;
             DROP INDEX renamed;
             ALTER TABLE t ADD CONSTRAINT rejected EXCLUDE (b WITH <>);
             CREATE TABLE invalid (a integer, CONSTRAINT invalid_key EXCLUDE (a WITH <))",
        )?;
        assert_eq!(child.get_index_impl(&renamed).unwrap().id(), index.id());
        assert!(
            child
                .get_table_impl(&table)
                .unwrap()
                .constraint("renamed")
                .is_some()
        );
        assert!(
            child
                .get_index_impl(&test_helpers::name("rejected"))
                .is_none()
        );
        assert!(
            child
                .get_table_impl(&test_helpers::name("invalid"))
                .is_none()
        );
        assert!(
            child
                .get_index_impl(&test_helpers::name("invalid_key"))
                .is_none()
        );
        let removed = test_helpers::apply(child, "ALTER TABLE t DROP CONSTRAINT renamed")?;
        assert!(removed.get_index_impl(&renamed).is_none());
        assert_modes(&removed, "t", 0, ActivationMode::Ordinary);
        let recreated = test_helpers::apply(
            removed,
            "ALTER TABLE t ADD CONSTRAINT original EXCLUDE (b WITH =) DEFERRABLE",
        )?;
        assert_ne!(recreated.get_index_impl(&name).unwrap().id(), index.id());
        assert_modes(&recreated, "t", 1, ActivationMode::Ordinary);
        let dropped = test_helpers::apply(recreated, "DROP TABLE t")?;
        assert!(dropped.get_index_impl(&name).is_none());
        assert_modes(&base, "t", 1, ActivationMode::Disabled);
        assert_eq!(base.get_index_impl(&name).unwrap().id(), index.id());
        Ok(())
    }

    #[test]
    fn exclusion_range() -> testresult::TestResult {
        let schema = test_helpers::apply(
            test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?),
            "CREATE TABLE t(r int4range, active boolean, CONSTRAINT ex EXCLUDE USING gist (r WITH &&) WITH (buffering=on) WHERE (active))",
        )?;
        let index = schema
            .get_index_impl(&test_helpers::name("ex"))
            .expect("range exclusion index");
        assert!(
            matches!(index.storage_parameter("buffering"),Some(IndexStorageValue::Buffering(policy)) if policy=="on")
        );
        assert!(index.predicate().is_some());
        assert_modes(&schema, "t", 0, ActivationMode::Ordinary);
        Ok(())
    }

    fn assert_modes(
        context: &impl TriggerInfoRead,
        table: &str,
        count: usize,
        expected: ActivationMode,
    ) {
        let name = FullName::with_schema("public", table);
        let members =
            context.relation_activation_triggers(&name, TriggerInventoryScope::complete());
        assert_eq!(members.len(), count, "{members:?}");
        let mut ids = std::collections::HashSet::new();
        for member in members {
            let TriggerInventoryMember::Generated(generated) = member else {
                panic!("expected a generated trigger");
            };
            assert!(ids.insert(generated.identity().clone()));
            assert_eq!(generated.mode(), expected);
        }
        assert!(
            context
                .relation_activation_triggers(&name, TriggerInventoryScope::non_internal())
                .is_empty()
        );
    }

    #[rstest::rstest]
    #[case::table("CREATE TABLE c(i integer, CONSTRAINT fk FOREIGN KEY(i) REFERENCES p)")]
    #[case::inline("CREATE TABLE c(i integer CONSTRAINT fk REFERENCES p)")]
    fn constraint_rename_preserves_both_trigger_owners(
        #[case] declaration: &str,
    ) -> testresult::TestResult {
        let parent = test_helpers::schema(&[
            "CREATE TABLE p(i integer PRIMARY KEY)",
            declaration,
            "ALTER TABLE p DISABLE TRIGGER ALL",
            "ALTER TABLE c DISABLE TRIGGER ALL",
        ])?
        .freeze();
        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE c RENAME CONSTRAINT fk TO renamed",
        )?;
        for table in ["p", "c"] {
            assert_modes(&renamed, table, 2, ActivationMode::Disabled);
        }
        let reused = test_helpers::apply(
            test_helpers::schema_creation_child(renamed.freeze()),
            "ALTER TABLE c ADD CONSTRAINT fk FOREIGN KEY(i) REFERENCES p; ALTER TABLE c ENABLE TRIGGER ALL; ALTER TABLE c DROP CONSTRAINT fk",
        )?;
        assert_modes(&reused, "p", 2, ActivationMode::Disabled);
        assert_modes(&reused, "c", 2, ActivationMode::Ordinary);
        assert_modes(&parent, "c", 2, ActivationMode::Disabled);
        Ok(())
    }

    #[test]
    fn self_reference_keeps_four_distinct_roles_after_rename() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TABLE t(i integer PRIMARY KEY, parent integer CONSTRAINT fk REFERENCES t);
            ALTER TABLE t DISABLE TRIGGER ALL",
        )?
        .freeze();
        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE t RENAME CONSTRAINT fk TO moved;
             ALTER TABLE t ADD CONSTRAINT fk FOREIGN KEY(parent) REFERENCES t;
             ALTER TABLE t DROP CONSTRAINT fk",
        )?;
        assert_modes(&renamed, "t", 4, ActivationMode::Disabled);
        assert_modes(&base, "t", 4, ActivationMode::Disabled);
        Ok(())
    }

    #[rstest::rstest]
    #[case::index("ALTER INDEX original RENAME TO renamed")]
    #[case::constraint("ALTER TABLE t RENAME CONSTRAINT original TO renamed")]
    fn index_rename_preserves_the_recheck_and_reuse_starts_fresh(
        #[case] rename: &str,
    ) -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TABLE t(a integer, b integer, CONSTRAINT original UNIQUE(a) DEFERRABLE);
             ALTER TABLE t DISABLE TRIGGER ALL",
        )?
        .freeze();
        let name = FullName::with_schema("public", "t");
        let inventory = |context: &dyn TriggerInfoRead| {
            context.relation_activation_triggers(&name, TriggerInventoryScope::complete())
        };
        let original = inventory(&base);
        let [TriggerInventoryMember::Generated(recheck)] = original.as_slice() else {
            panic!("expected one recheck");
        };
        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            &format!("{rename}; ALTER TABLE t ADD CONSTRAINT original UNIQUE(b) DEFERRABLE"),
        )?;
        let old_id = base
            .get_index_impl(&test_helpers::name("original"))
            .unwrap()
            .id();
        assert_eq!(
            renamed
                .get_index_impl(&test_helpers::name("renamed"))
                .unwrap()
                .id(),
            old_id
        );
        assert_ne!(
            renamed
                .get_index_impl(&test_helpers::name("original"))
                .unwrap()
                .id(),
            old_id
        );
        let members = inventory(&renamed);
        assert_eq!(members.len(), 2);
        let mut retained = 0;
        for member in members {
            let TriggerInventoryMember::Generated(member) = member else {
                panic!("expected recheck")
            };
            if member.identity() == recheck.identity() {
                retained += 1;
                assert_eq!(member.mode(), ActivationMode::Disabled);
            } else {
                assert_eq!(member.mode(), ActivationMode::Ordinary);
            }
        }
        assert_eq!(retained, 1);
        let enabled = test_helpers::apply(renamed, "ALTER TABLE t ENABLE TRIGGER ALL")?;
        assert_modes(&enabled, "t", 2, ActivationMode::Ordinary);
        assert_modes(&base, "t", 1, ActivationMode::Disabled);
        Ok(())
    }

    #[test]
    fn foreign_key_modes_follow_the_owner_and_constraint_lifetime() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TABLE p(id integer CONSTRAINT p_key PRIMARY KEY);
             CREATE TABLE c(id integer);
             ALTER TABLE c ADD CONSTRAINT fk FOREIGN KEY(id) REFERENCES p(id);
             ALTER TABLE p DISABLE TRIGGER ALL;
             ALTER TABLE p ENABLE TRIGGER USER",
        )?
        .freeze();
        assert_modes(&base, "p", 2, ActivationMode::Disabled);
        assert_modes(&base, "c", 2, ActivationMode::Ordinary);
        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE c DISABLE TRIGGER ALL;
             ALTER INDEX p_key RENAME TO renamed_key",
        )?;
        assert_modes(&renamed, "p", 2, ActivationMode::Disabled);
        assert_modes(&renamed, "c", 2, ActivationMode::Disabled);
        let enabled = test_helpers::apply(renamed, "ALTER TABLE c ENABLE TRIGGER ALL")?;
        assert_modes(&enabled, "p", 2, ActivationMode::Disabled);
        assert_modes(&enabled, "c", 2, ActivationMode::Ordinary);
        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE p ENABLE TRIGGER ALL, DISABLE TRIGGER missing",
        )?;
        assert_modes(&rejected, "p", 2, ActivationMode::Disabled);
        let dropped = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE c DROP CONSTRAINT fk",
        )?;
        assert_modes(&dropped, "p", 0, ActivationMode::Ordinary);
        assert_modes(&dropped, "c", 0, ActivationMode::Ordinary);
        assert_modes(&base, "p", 2, ActivationMode::Disabled);
        let recreated = test_helpers::apply(
            test_helpers::schema_creation_child(dropped.freeze()),
            "ALTER TABLE c ADD CONSTRAINT fk FOREIGN KEY(id) REFERENCES p(id)",
        )?;
        assert_modes(&recreated, "p", 2, ActivationMode::Ordinary);
        let removed = test_helpers::apply(recreated, "DROP TABLE p CASCADE")?;
        assert_modes(&removed, "c", 0, ActivationMode::Ordinary);
        Ok(())
    }

    #[test]
    fn self_references_and_deferred_keys_have_distinct_roles() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TABLE t(id integer PRIMARY KEY, a integer REFERENCES t(id),
              b integer REFERENCES t(id), UNIQUE(a) DEFERRABLE);
             ALTER TABLE t DISABLE TRIGGER ALL",
        )?;
        assert_modes(&context, "t", 9, ActivationMode::Disabled);
        let enabled = test_helpers::apply(
            test_helpers::schema_creation_child(context.freeze()),
            "ALTER TABLE t ENABLE TRIGGER ALL",
        )?;
        assert_modes(&enabled, "t", 9, ActivationMode::Ordinary);
        Ok(())
    }
}

impl crate::context::TriggerInfoRead for SchemaCatalog {
    fn internal_trigger_mode(&self, identity: &InternalTriggerIdentity) -> ActivationMode {
        if let Some(mode) = self.internal_modes.get(identity) {
            *mode
        } else if self.removed_generators.contains(identity.generator()) {
            ActivationMode::Ordinary
        } else {
            self.base.internal_trigger_mode(identity)
        }
    }

    fn relation_activation_triggers(
        &self,
        relation: &FullName,
        scope: TriggerInventoryScope,
    ) -> Vec<TriggerInventoryMember> {
        let mut members = Vec::new();
        let refs = if let Some(table) = self.get_table_impl(relation) {
            if scope.includes_internal() {
                self.generated_inventory(table, &mut members);
            }
            table.triggers()
        } else {
            self.foreign_table(relation)
                .expect("resolved activation relation")
                .triggers()
        };
        members.extend(
            refs.names()
                .iter()
                .map(|name| TriggerIdentity::postgres(relation, name))
                .filter(|identity| self.trigger(identity).is_some())
                .map(|identity| TriggerInventoryMember::user_defined(&identity)),
        );
        members
    }

    fn partition_trigger_clones(&self, identity: &TriggerIdentity) -> Vec<TriggerIdentity> {
        let parent = identity.clone().bind_in_catalog(self);
        let Some(id) = parent.table_id() else {
            return Vec::new();
        };
        let mut result = Vec::new();
        for child in self.partition_children(&DependencyIdentity::Table(id)) {
            let key = match child {
                DependencyIdentity::Table(id) => self.get_table_by_id(*id).map(|(key, _)| key),
                DependencyIdentity::ForeignTable(id) => self
                    .foreign_table_binding(*id)
                    .map(|binding| binding.name()),
                _ => None,
            };
            if let Some(key) = key
                && let Some(trigger) = self.trigger(&TriggerIdentity::postgres(key, parent.name()))
                && trigger.partition_parent() == Some(&parent)
            {
                result.push(trigger.identity().clone());
                result.extend(self.partition_trigger_clones(trigger.identity()));
            }
        }
        result
    }
    fn trigger_entry(&self, identity: &TriggerIdentity) -> Option<Option<&CreateTrigger>> {
        self.triggers.entry(identity)
    }
    fn trigger_is_cancelled(&self, identity: &TriggerIdentity) -> bool {
        let binding = identity.clone().bind_in_catalog(self);
        matches!(self.trigger_entry(&binding), Some(None))
    }
    fn trigger(&self, identity: &TriggerIdentity) -> Option<&CreateTrigger> {
        let binding = identity.clone().bind_in_catalog(self);
        if let Some(id) = binding.view_id() {
            self.get_view_by_id(id)?;
        }
        // Schema-scoped triggers remain visible until explicitly removed.
        self.trigger_entry(&binding)?
    }
}

fn defined_keys<K, V>(
    entries: &std::collections::HashMap<K, Option<V>>,
) -> impl Iterator<Item = &K> {
    entries
        .iter()
        .filter(|(_, value)| value.is_some())
        .map(|(key, _)| key)
}

impl SchemaCatalog {
    fn visit_local_names(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (key, schema) in self.schemas.iter() {
            if schema.is_some() {
                visit(NamedCatalogKind::Schema, &FullName::from_local_name(&key));
            }
        }
        self.languages.list(visit);
        self.visit_relation_names(visit);
        self.visit_extension_names(visit);
        self.foreign_servers.list(visit);
        for name in defined_keys(&self.access_methods) {
            visit(
                NamedCatalogKind::AccessMethod,
                &FullName::from_local_name(name),
            );
        }
        for name in defined_keys(&self.text_search_parsers) {
            visit(NamedCatalogKind::TextSearchParser, name);
        }
        for name in defined_keys(&self.text_search_templates) {
            visit(NamedCatalogKind::TextSearchTemplate, name);
        }
        for name in defined_keys(&self.text_search_configurations) {
            visit(NamedCatalogKind::TextSearchConfiguration, name);
        }
        for name in defined_keys(&self.text_search_dictionaries) {
            visit(NamedCatalogKind::TextSearchDictionary, name);
        }
        self.rules.visit_local(|identity| {
            if let Some(name) = identity.current_target(self) {
                visit(NamedCatalogKind::Rule(name), identity.name());
            }
        });
        self.triggers.visit_local(|identity| {
            visit(
                NamedCatalogKind::Trigger(identity.current_relation(self)),
                identity.name(),
            );
        });
        for (name, class) in &self.operator_classes {
            visit(NamedCatalogKind::OperatorClass(class.access_method()), name);
        }
        for key in defined_keys(&self.operator_families) {
            visit(NamedCatalogKind::OperatorFamily(key.method()), key.name());
        }
    }

    fn visit_relation_names(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (key, kind) in self.objects.iter() {
            let name: FullName = key.parse().expect("canonical relation key");
            if self.renamed_relations.contains(&name)
                || (*kind == Kind::index() && self.indexes.get(&name).is_none())
            {
                continue;
            }
            visit(NamedCatalogKind::Relation(*kind), &name);
        }
    }

    fn visit_extension_names(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for (name, _) in self.extensions.iter() {
            if self.dropped_extensions.contains(&name) {
                continue;
            }
            visit(
                NamedCatalogKind::Extension,
                &FullName::from_local_name(&name),
            );
        }
        for name in self.installed_extensions.keys() {
            if !self.extensions.contains(name) && !self.dropped_extensions.contains(name) {
                visit(
                    NamedCatalogKind::Extension,
                    &FullName::from_local_name(name),
                );
            }
        }
    }
}

impl BaseParseContext for SchemaCatalog {
    fn visit_schema_keys(&self, visit: &mut dyn FnMut(&FullName, Option<&str>)) {
        self.base.visit_schema_keys(visit);
        self.visit_local_names(&mut |kind, name| match kind {
            NamedCatalogKind::OperatorClass(method) | NamedCatalogKind::OperatorFamily(method) => {
                visit(name, Some(method))
            }
            _ => visit(name, None),
        });
        self.local_operators(&mut |name, _, _| visit(name, None));
        for name in defined_keys(&self.collations.entries).chain(self.conversions.names()) {
            visit(name, None);
        }
    }

    fn local_operators(&self, visit: &mut OperatorSignatureVisitor<'_>) {
        // A layer can retain inherited siblings beside its own declarations.
        // Comparing signatures with the parent would also drop a local recreation.
        for map in [
            &self.binary_operators,
            &self.left_unary_operators,
            &self.right_unary_operators,
        ] {
            for (key, definition) in map.iter() {
                let Some(operator) = OperatorName::from_catalog_key(&key) else {
                    continue;
                };
                let name = operator.full_name().expect("valid operator name");
                definition.visit_operands(|left, right| visit(&name, left, right));
            }
        }
    }

    fn local_routines(&self, visit: &mut dyn FnMut(&FullName, &Function)) {
        self.functions.visit_definitions(visit);
    }
    #[cfg(not(test))]
    fn local_named_objects(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        self.visit_local_names(visit);
        self.foreign_data_wrappers.list(visit);
        self.types.visit_listed_types(visit);
    }

    fn dependency_targets(&self, dependent: &DependencyIdentity) -> &[DependencyIdentity] {
        if let DependencyIdentity::Type(reference) = dependent
            && reference
                .full_name()
                .is_some_and(|name| self.type_name_is_masked(name))
        {
            return &[];
        }
        let dependent = &self.bind_type_dependency(dependent);
        self.dependencies
            .sources(dependent)
            .unwrap_or_else(|| self.base.dependency_targets(dependent))
    }

    fn language_definition(&self, name: &FullName) -> Option<&LanguageDefinition> {
        self.languages.get(name)
    }

    fn registered_dependents(&self, target: &DependencyIdentity) -> &[DependencyRegistration] {
        if let DependencyIdentity::Type(reference) = target
            && reference
                .full_name()
                .is_some_and(|name| self.type_name_is_masked(name))
        {
            return &[];
        }
        let target = &self.bind_type_dependency(target);
        self.dependencies
            .get(target)
            .unwrap_or_else(|| self.base.registered_dependents(target))
    }

    fn sqlite_relation_identity(&self, name: &FullName) -> Option<FullName> {
        let identity = name.sqlite_identity();
        if self.renamed_relations.contains(&identity) {
            return None;
        }
        if let Some(name) = self.tables.sqlite_name(&identity) {
            Some(name)
        } else if self.views.get(&identity).is_some() {
            Some(identity)
        } else {
            self.base.sqlite_relation_identity(name)
        }
    }

    fn metadata(&self) -> &::sql_fun_core::SqlFunMetadata {
        &self.metadata
    }

    fn get_args(&self) -> &SqlFunArgs {
        &self.args
    }

    fn get_source_file_path(&self) -> Option<&Path> {
        Some(self.sql_source_file.path())
    }
}

impl SchemaCatalog {
    fn mask_trigger(&mut self, identity: &TriggerIdentity, source: Option<&SourcePathWithSpan>) {
        let identity = identity.clone().bind_in_catalog(self);
        self.clear_dependency_sources(&DependencyIdentity::Trigger(Arc::new(identity.clone())));
        self.triggers.remove(&identity, source);
    }
}

impl SchemaFileContext {
    fn update_activation(
        &mut self,
        identity: &ActivationIdentity,
        mode: ActivationMode,
    ) -> Result<(), AnalysisError> {
        match identity {
            ActivationIdentity::InternalTrigger(identity) => {
                self.inner
                    .catalog
                    .internal_modes
                    .insert(identity.clone(), mode);
            }
            ActivationIdentity::Trigger(identity) => {
                let mut trigger = self.trigger(identity).cloned().ok_or_else(|| {
                    AnalysisError::unexpected_input_error("resolved activation trigger is absent")
                })?;
                trigger.set_activation(mode);
                self.store_trigger(&trigger);
            }
            ActivationIdentity::Rule(identity) => {
                let mut rule = self.rule(identity).cloned().ok_or_else(|| {
                    AnalysisError::unexpected_input_error("resolved activation rule is absent")
                })?;
                rule.set_activation(mode);
                self.store_rule(identity, Some(&rule));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_internal_activation {
    use crate::{
        context::{ParseContext, TriggerInfoRead, TriggerInventoryMember, TriggerInventoryScope},
        names::FullName,
        sem::{ActivationIdentity, ActivationMode},
        test_helpers,
    };

    #[test]
    fn generated_modes_are_independent_across_layers() -> testresult::TestResult {
        let mut first = test_helpers::postgres(
            "CREATE TABLE p(id integer PRIMARY KEY);
             CREATE TABLE c(id integer REFERENCES p(id))",
        )?;
        let name = FullName::with_schema("public", "c");
        let members = first.relation_activation_triggers(&name, TriggerInventoryScope::complete());
        let [
            TriggerInventoryMember::Generated(a),
            TriggerInventoryMember::Generated(b),
        ] = members.as_slice()
        else {
            panic!("expected both foreign key checks");
        };
        first.update_activation(
            &ActivationIdentity::internal_trigger(a.identity()),
            ActivationMode::Replica,
        )?;
        let parent = first.freeze();
        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.update_activation(
            &ActivationIdentity::internal_trigger(b.identity()),
            ActivationMode::Always,
        )?;
        let frozen = child.freeze();
        assert_eq!(
            parent.internal_trigger_mode(a.identity()),
            ActivationMode::Replica
        );
        assert_eq!(
            parent.internal_trigger_mode(b.identity()),
            ActivationMode::Ordinary
        );
        assert_eq!(
            frozen.internal_trigger_mode(a.identity()),
            ActivationMode::Replica
        );
        assert_eq!(
            frozen.internal_trigger_mode(b.identity()),
            ActivationMode::Always
        );
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn remove_dependent_trigger(
        &mut self,
        source: Option<&SourcePathWithSpan>,
        identity: &TriggerIdentity,
    ) -> Result<(), AnalysisError> {
        let target = identity.current_relation(self).cloned().ok_or_else(|| {
            AnalysisError::unexpected_input_error("dependent trigger owner is absent")
        })?;
        self.dissociate_trigger_from_relation(&target, identity.name())?;
        self.inner.catalog.mask_trigger(identity, source);
        Ok(())
    }

    fn dissociate_trigger_from_relation(
        &mut self,
        target: &FullName,
        name: &FullName,
    ) -> Result<(), AnalysisError> {
        if let Some(mut table) = self.get_table_impl(target).cloned() {
            table.dissociate_trigger(name);
            self.inner.catalog.tables.insert_create_table(target, table);
        } else if let Some(mut table) = self.foreign_table(target).cloned() {
            table.dissociate_trigger(name);
            self.inner.catalog.foreign_tables.insert(target, table);
        } else if let Some(mut view) = self.get_view_impl(target).cloned() {
            view.dissociate_trigger(name);
            self.inner.catalog.insert_view(target, &view);
        } else {
            self.report_analysis_problem(AnalysisProblem::trigger(&TriggerProblem::target(
                target,
            )))?;
        }
        Ok(())
    }

    fn store_trigger(&mut self, trigger: &CreateTrigger) {
        self.inner.catalog.triggers.store(trigger);
    }
}

impl SchemaFileContext {
    fn register_trigger_definition(
        &mut self,
        trigger: &CreateTrigger,
    ) -> Result<(), AnalysisError> {
        if self.dialect() == Dialect::postgres() {
            let mut references = TypeReferences::default();
            trigger.visit_references(&mut references)?;
            let identity = Arc::new(trigger.identity().clone());
            let dependent = DependencyIdentity::Trigger(identity.clone());
            let owner = dependent.rule_or_trigger_owner(self).ok_or_else(|| {
                AnalysisError::unexpected_input_error(
                    "published PostgreSQL trigger has no bound owner",
                )
            })?;
            let function = trigger.body().function_reference().ok_or_else(|| {
                AnalysisError::unexpected_input_error(
                    "published PostgreSQL trigger has no function",
                )
            })?;
            let routine = DependencyIdentity::Routine(Arc::new(OwnershipIdentity::with_arguments(
                ObjectKind::FUNCTION,
                function.name(),
                &[],
            )));
            let action = Arc::new(DependentTrigger::new(identity));
            let normal = DependencyRegistration::new(
                dependent.clone(),
                DependencyKind::Normal,
                action.clone(),
            );
            let catalog = &mut self.inner.catalog;
            catalog.clear_dependency_sources(&dependent);
            catalog.register_dependency(
                owner,
                DependencyRegistration::new(dependent, DependencyKind::Owned, action),
            );
            catalog.register_dependency(routine, normal.clone());
            if trigger.identity().foreign_table_id().is_some() {
                let targets = catalog
                    .semantic_dependency_targets(|visitor| trigger.visit_references(visitor))?;
                for target in targets.into_vec() {
                    if matches!(target, DependencyIdentity::ForeignColumn(..)) {
                        catalog.register_dependency(target, normal.clone());
                    }
                }
            }
            for reference in references.into_types() {
                catalog.register_type_action(&reference, normal.clone());
            }
        } else if self.dialect() == Dialect::sqlite() {
            // Attachment is tracked separately on the owning table or view.
            let identity = Arc::new(trigger.identity().clone());
            let registration = DependencyRegistration::new(
                DependencyIdentity::Trigger(identity.clone()),
                DependencyKind::Normal,
                Arc::new(DependentTrigger::new(identity)),
            );
            self.inner
                .catalog
                .refresh_semantic_dependencies(registration, |visitor| {
                    trigger.visit_program_references(visitor)
                })?;
        }
        self.store_trigger(trigger);
        Ok(())
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod test_sqlite_trigger_registration {
    use crate::{
        context::{
            BaseParseContext, TableInfoRead, TriggerInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::TriggerIdentity,
        test_helpers::{sqlite, sqlite_schema},
    };
    use std::sync::Arc;

    #[rstest::rstest]
    #[case::assignment("BEGIN UPDATE t SET a = NEW.id; END")]
    #[case::read("BEGIN SELECT a FROM t; END")]
    #[case::predicate("WHEN EXISTS (SELECT 1 FROM t WHERE t.a = NEW.id) BEGIN SELECT 1; END")]
    fn tracks_references_across_rename_and_drop(#[case] program: &str) -> testresult::TestResult {
        let context = sqlite_schema(&[
            "CREATE TABLE t(a, b)",
            "CREATE TABLE events(id)",
            &format!("CREATE TRIGGER audit AFTER INSERT ON events {program}"),
        ])?;
        let table = context
            .get_table_impl(&FullName::with_schema("main", "t"))
            .unwrap()
            .id();
        let identity = Arc::new(TriggerIdentity::sqlite(&FullName::with_schema(
            "main", "audit",
        )));
        let dependent = DependencyIdentity::Trigger(identity);
        let a = DependencyIdentity::TableColumn(table, "a".into());
        let b = DependencyIdentity::TableColumn(table, "b".into());
        let c = DependencyIdentity::TableColumn(table, "c".into());
        assert!(context.dependency_targets(&dependent).contains(&a));
        assert!(!context.dependency_targets(&dependent).contains(&b));
        assert!(
            context
                .direct_dependents(&a)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        let renamed = sqlite(context, "ALTER TABLE t RENAME a TO c")?.into_context();
        assert!(renamed.problems().is_empty());
        assert!(!renamed.dependency_targets(&dependent).contains(&a));
        assert!(
            renamed
                .direct_dependents(&c)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        assert!(renamed.dependency_targets(&dependent).contains(&c));
        assert!(
            !renamed
                .direct_dependents(&a)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        let dropped = sqlite(renamed, "DROP TRIGGER audit")?.into_context();
        assert!(dropped.dependency_targets(&dependent).is_empty());
        assert!(dropped.direct_dependents(&c).is_empty());
        Ok(())
    }

    #[test]
    fn relation_reference_is_separate_from_attachment() -> testresult::TestResult {
        let context = sqlite_schema(&[
            "CREATE TABLE t(a)",
            "CREATE TABLE events(id)",
            "CREATE TRIGGER audit AFTER INSERT ON events BEGIN DELETE FROM t; END",
        ])?;
        let table = context
            .get_table_impl(&FullName::with_schema("main", "t"))
            .unwrap()
            .id();
        let identity = TriggerIdentity::sqlite(&FullName::with_schema("main", "audit"));
        let dependent = DependencyIdentity::Trigger(Arc::new(identity.clone()));
        let edges = context.direct_dependencies(&dependent);
        let reference = edges
            .iter()
            .find(|edge| edge.target() == &DependencyIdentity::Table(table))
            .unwrap();
        assert_eq!(reference.kind(), DependencyKind::Normal);
        let remaining = sqlite(context, "DROP TABLE t")?.into_context();
        assert_eq!(
            remaining.trigger(&identity).unwrap().target(&remaining),
            Some(&FullName::with_schema("main", "events"))
        );
        Ok(())
    }
}

impl crate::context::TriggerInfoWrite for SchemaFileContext {
    fn register_trigger(mut self, trigger: &CreateTrigger) -> Result<Self, AnalysisError> {
        self.register_trigger_definition(trigger)?;
        Ok(self)
    }
    fn associate_trigger(
        mut self,
        target: &FullName,
        name: &FullName,
    ) -> Result<Self, AnalysisError> {
        if let Some(mut table) = self.get_table_impl(target).cloned() {
            table.associate_trigger(name);
            self.inner.catalog.tables.insert_create_table(target, table);
        } else if let Some(mut table) = self.foreign_table(target).cloned() {
            table.associate_trigger(name);
            self.inner.catalog.foreign_tables.insert(target, table);
        } else if let Some(mut view) = self.get_view_impl(target).cloned() {
            view.associate_trigger(name);
            self.inner.catalog.insert_view(target, &view);
        } else {
            self.report_analysis_problem(AnalysisProblem::trigger(&TriggerProblem::target(
                target,
            )))?;
        }
        Ok(self)
    }
    fn cancel_trigger(
        mut self,
        identity: &TriggerIdentity,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Self, AnalysisError> {
        self.inner.catalog.mask_trigger(identity, source);
        Ok(self)
    }
    fn dissociate_trigger(
        mut self,
        target: &FullName,
        name: &FullName,
    ) -> Result<Self, AnalysisError> {
        self.dissociate_trigger_from_relation(target, name)?;
        Ok(self)
    }
}

impl crate::context::ParameterTypeHintRead for SchemaFileContext {
    fn get_parameter_typehint(&self, index: usize) -> Option<TypeReference> {
        self.inner.parameter_type_hints.lookup(index)
    }
}

#[cfg(test)]
mod test_parameter_type_hint_read {

    use crate::{
        context::{ParameterTypeHintRead, ParameterTypeHintWrite},
        sem::TypeReference,
        test_helpers::type_hint_context as context,
    };

    #[rstest::rstest]
    #[case::first(1, Some("int4"))]
    #[case::second(2, Some("text"))]
    #[case::missing(3, None)]
    #[case::zero(0, None)]
    #[case::beyond(4, None)]
    #[case::maximum(usize::MAX, None)]
    fn maps_sql_numbers(#[case] index: usize, #[case] expected: Option<&str>) {
        let mut context = context();
        context
            .setup_typehinting(&[Some("int4"), Some("text"), None])
            .unwrap();
        assert_eq!(
            context.get_parameter_typehint(index),
            expected.map(TypeReference::from_master_type_name)
        );
    }
}

impl crate::context::ParameterTypeHintWrite for SchemaFileContext {
    fn setup_typehinting(&mut self, hints: &[Option<&str>]) -> Result<(), AnalysisError> {
        self.inner.parameter_type_hints = ParameterTypeHints::resolve(hints, self)?;
        Ok(())
    }
}

#[cfg(test)]
mod test_parameter_type_hint_write {
    #[cfg(feature = "sqlite")]
    use crate::ast::Dialect;
    use crate::{
        context::{ParameterTypeHintRead, ParameterTypeHintWrite},
        names::{FullName as NamesFullName, SchemaName},
        sem::{PgBuiltInType, TypeReference},
        test_helpers::{TestParseContext, type_hint_context as context},
    };

    #[rstest::rstest]
    #[case::unqualified("int4", "int4")]
    #[case::qualified("pg_catalog.int4", "int4")]
    #[case::quoted(r#""pg_catalog"."int4""#, "int4")]
    #[case::array("int4[]", "_int4")]
    #[case::sql_alias("INTEGER", "int4")]
    #[case::sql_boolean("BOOLEAN", "bool")]
    #[case::sql_array("integer[2][]", "_int4")]
    #[case::sql_array_keyword("integer ARRAY[2]", "_int4")]
    #[case::unicode(r#"U&"int\0034""#, "int4")]
    fn resolves_existing_type_name_spelling(#[case] hint: &str, #[case] expected: &str) {
        let mut context = context();
        context.setup_typehinting(&[Some(hint)]).unwrap();
        assert_eq!(
            context.get_parameter_typehint(1),
            Some(TypeReference::from_master_type_name(expected))
        );
    }

    #[rstest::rstest]
    #[case::unknown("no_such_type")]
    #[case::wrong_schema("absent.int4")]
    #[case::syntax("int4[")]
    #[case::empty("")]
    #[case::two_types("int4, text")]
    #[case::extra_statement("int4; SELECT 1")]
    #[case::typmod("varchar(100)")]
    #[case::numeric_typmod("numeric(5,2)")]
    #[case::interval_typmod("interval day to second")]
    fn failure_is_atomic(#[case] invalid: &str) {
        let mut context = context();
        context
            .setup_typehinting(&[Some("text"), Some("bool")])
            .unwrap();
        let error = context
            .setup_typehinting(&[Some("int4"), Some(invalid)])
            .unwrap_err();
        assert!(error.to_string().contains("parameter $2"));
        assert_eq!(
            context.get_parameter_typehint(1),
            Some(PgBuiltInType::text())
        );
        assert_eq!(
            context.get_parameter_typehint(2),
            Some(PgBuiltInType::bool())
        );
    }

    #[rstest::rstest]
    #[case::empty(&[])]
    #[case::all_absent(&[None, None])]
    fn replaces_previous_setup(#[case] replacement: &[Option<&str>]) {
        let mut context = context();
        context
            .setup_typehinting(&[Some("int4"), Some("text")])
            .unwrap();
        context.setup_typehinting(replacement).unwrap();
        assert_eq!(context.get_parameter_typehint(1), None);
        assert_eq!(context.get_parameter_typehint(2), None);
    }

    #[rstest::rstest]
    #[case::punctuation(r#""a.b""#, "a.b")]
    #[case::quotes(r#""a""b""#, "a\"b")]
    #[case::literal_suffix(r#""kind[]""#, "kind[]")]
    #[case::quoted_alias(r#""integer""#, "integer")]
    fn preserves_quoted_type_identity(#[case] hint: &str, #[case] logical: &str) {
        let mut context = TestParseContext::default();
        context.set_get_search_path_result(&[SchemaName::from("public")]);
        let expected = TypeReference::from_full_name(NamesFullName::with_schema("public", logical));
        context.setup_type(expected.clone());
        context.setup_typehinting(&[Some(hint)]).unwrap();
        assert_eq!(context.get_parameter_typehint(1), Some(expected));
    }

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    #[case::double_quote(r#""a.b""#, "a.b", false)]
    #[case::literal_suffix(r#""kind[]""#, "kind[]", false)]
    #[case::backtick("`kind`", "kind", false)]
    #[case::bracket("[kind]", "kind", false)]
    #[case::multiword("DOUBLE PRECISION", "DOUBLE PRECISION", false)]
    #[case::array("kind[]", "kind", true)]
    fn preserves_sqlite_type_identity(
        #[case] hint: &str,
        #[case] logical: &str,
        #[case] array: bool,
    ) {
        let mut context = TestParseContext::default().with_dialect(Dialect::sqlite());
        context.set_get_search_path_result(&[SchemaName::from("main")]);
        let element = TypeReference::from_full_name(NamesFullName::with_schema("main", logical));
        context.setup_type(element.clone());
        let expected = if array { element.array_type() } else { element };
        context.setup_typehinting(&[Some(hint)]).unwrap();
        assert_eq!(context.get_parameter_typehint(1), Some(expected));
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_unknown_type_remains_explicit() {
        let mut context = TestParseContext::default().with_dialect(Dialect::sqlite());
        context.set_get_search_path_result(&[SchemaName::from("pg_catalog")]);
        let expected = TypeReference::from_master_type_name("unknown");
        context.setup_type(expected.clone());
        context.setup_typehinting(&[Some("unknown")]).unwrap();
        assert_eq!(context.get_parameter_typehint(1), Some(expected));
    }
}

impl ParseContext for SchemaFileContext {
    fn install_collation(mut self, definition: &CollationDefinition) -> Self {
        self.inner.catalog.collations.install(definition);
        let name = definition.qualified_name();
        self.inner.catalog.register_namespace(
            &name,
            dependency::DependentCollation::registration(&name, DependencyKind::Normal),
        );
        self.record_named_extension_member(ObjectKind::COLLATION, &name);
        self
    }
    fn apply_drop_operator_class(
        mut self,
        drop: &DropOperatorClass,
    ) -> Result<Self, AnalysisError> {
        if let Some(plan) = drop.removals() {
            plan.apply(
                &mut self,
                DependencyRemovalSource::from_class_drop(drop.source()),
            )?;
        }
        Ok(self)
    }
    fn apply_drop_operator_family(
        mut self,
        drop: &DropOperatorFamily,
    ) -> Result<Self, AnalysisError> {
        if let Some(plan) = drop.removals() {
            plan.apply(
                &mut self,
                DependencyRemovalSource::from_family_drop(drop.source()),
            )?;
        }
        Ok(self)
    }
    fn apply_drop_collation(mut self, drop: &DropCollation) -> Result<Self, AnalysisError> {
        if !drop.applicable() {
            return Ok(self);
        }
        let source = DependencyRemovalSource::from_collation_drop(drop.source());
        self.apply_dependency_removals(drop.removals(), source)?;
        for name in drop
            .targets()
            .iter()
            .filter_map(CatalogNameLookup::resolved_name)
        {
            dependency::DependentCollation::drop_named(name, &mut self, source)?;
        }
        Ok(self)
    }
    fn apply_drop_extension(mut self, statement: &DropExtension) -> Result<Self, AnalysisError> {
        if let Some(removals) = statement.removals() {
            removals.apply(
                &mut self,
                DependencyRemovalSource::from_extension_drop(statement),
            )?;
        }
        Ok(self)
    }
    fn apply_drop_index(mut self, statement: &DropIndex) -> Result<Self, AnalysisError> {
        if let Some(removals) = statement.removals() {
            removals.apply(
                &mut self,
                DependencyRemovalSource::from_index_drop(statement),
            )?;
        }
        Ok(self)
    }

    fn apply_rename_schema(self, statement: &RenameSchema) -> Result<Self, AnalysisError> {
        self.rename_schema(statement)
    }
    fn apply_drop_schema(mut self, statement: &DropSchema) -> Result<Self, AnalysisError> {
        if let Some(removals) = statement.removals() {
            removals.apply(
                &mut self,
                DependencyRemovalSource::from_schema_drop(statement),
            )?;
        }
        Ok(self)
    }

    fn sqlite_database(&self, name: &str) -> Option<SchemaName> {
        if let Some(builtin) = ["main", "temp"]
            .into_iter()
            .find(|builtin| name.eq_ignore_ascii_case(builtin))
        {
            return Some(SchemaName::from(builtin));
        }
        todo!("SQLite attached database catalog (#550)")
    }

    fn sqlite_registered_collation(&self, _name: &FullName) -> Option<FullName> {
        todo!("SQLite registered collation inventory (#1345)")
    }

    fn turso_locale_collation(&self, _name: &FullName) -> Option<FullName> {
        todo!("Turso locale collation identity (#1345)")
    }

    fn index_uses_collation(&self, _collation: &FullName) -> bool {
        todo!("Index collation references (#1345)")
    }

    fn index_has_custom_method(&self, _name: &FullName) -> bool {
        todo!("Turso index method catalog (#552)")
    }

    fn index_is_backing_btree(&self, _name: &FullName) -> bool {
        todo!("Turso backing B-tree catalog (#552)")
    }

    fn sqlite_maintenance_index(&self, name: &FullName) -> Option<FullName> {
        if let Some(index) = self.get_index(name) {
            return Some(index.name().clone());
        }
        // A relation and an index cannot share a name in one SQLite database.
        if name.schema().is_some() && self.sqlite_relation_identity(name).is_some() {
            return None;
        }
        todo!("SQLite index catalog for ANALYZE (#552)")
    }

    fn apply_create_cast(mut self, statement: &CreateCast) -> Result<Self, AnalysisError> {
        let (source, target, _) = statement.entry();
        let source = source.bind_in(&self);
        let target = target.bind_in(&self);
        if !source.binding_failed() && !target.binding_failed() {
            let definition = Cast::from_create_cast(statement, &self);
            let dependent = DependencyIdentity::cast(&source, &target);
            let DependencyIdentity::Cast(identity) = &dependent else {
                unreachable!("cast identity");
            };
            let edge = DependentCast::registration(identity);
            for reference in [&source, &target] {
                self.inner
                    .catalog
                    .register_type_action(reference, edge.clone());
            }
            if let Some(routine) = definition.schema_function() {
                self.inner.catalog.register_dependency(
                    DependencyIdentity::Routine(Arc::new(routine.clone())),
                    edge,
                );
            }
            self.record_extension_member(&OwnershipIdentity::cast(&[
                Some(source.clone()),
                Some(target.clone()),
            ]));
            self.insert_cast(source, target, definition);
        }
        Ok(self)
    }

    fn apply_drop_cast(mut self, statement: &DropCast) -> Result<Self, AnalysisError> {
        if let Some(identity) = statement.removal() {
            let mut removals = statement.dependency_removals().to_vec();
            removals.push(DependentCast::registration(identity));
            self.apply_dependency_removals(&removals, statement.removal_source())?;
        }
        Ok(self)
    }

    fn apply_create_operator(mut self, statement: &CreateOperator) -> Result<Self, AnalysisError> {
        let Some((identity, mut definition)) = Operator::from_create_operator(statement, &self)
        else {
            return Ok(self);
        };
        let name = identity.name().to_name_string();
        let previous = self
            .inner
            .catalog
            .get_operator_op(identity.name(), identity.binary(), true);
        if let Some(previous) = previous {
            if let (Some(new), Some(old)) = (definition.as_binary_mut(), previous.as_binary()) {
                new.extend_from_slice(old)
            }
            if let (Some(new), Some(old)) =
                (definition.as_right_unary_mut(), previous.as_right_unary())
            {
                new.extend_from_slice(old)
            }
        }
        if identity.binary() {
            self.inner
                .catalog
                .binary_operators
                .insert(&name, definition);
        } else {
            self.inner
                .catalog
                .right_unary_operators
                .insert(&name, definition);
        }
        let identity_arc = Arc::new(identity.clone());
        let action = Arc::new(DependentOperator::new(identity_arc.clone()));
        let edge = DependencyRegistration::new(
            DependencyIdentity::Operator(identity_arc),
            DependencyKind::Normal,
            action,
        );
        for reference in statement.declared_type_references() {
            self.inner
                .catalog
                .register_type_action(reference, edge.clone());
        }
        if let Some(qualified) = identity.name().full_name() {
            self.inner.catalog.register_namespace(&qualified, edge);
        }
        let links = statement.links();
        self.inner
            .catalog
            .operator_links
            .insert(identity.clone(), Some(links.clone()));
        for commutator in [true, false] {
            if let Some(related) = links.target(commutator)
                && related != identity
            {
                let links = self
                    .inner
                    .catalog
                    .operator_links(related)
                    .cloned()
                    .unwrap_or_default();
                self.inner.catalog.operator_links.insert(
                    related.clone(),
                    Some(links.with_reciprocal(commutator, identity)),
                );
            }
        }
        if let Some(member) = identity.extension_member() {
            self.record_extension_member(&member);
        }
        Ok(self)
    }

    fn apply_drop_operator(mut self, statement: &DropOperator) -> Result<Self, AnalysisError> {
        statement.apply(&mut self)?;
        Ok(self)
    }

    fn apply_alter_operator(mut self, statement: &AlterOperator) -> Result<Self, AnalysisError> {
        self.inner.catalog.operator_links.extend(
            statement
                .updates()
                .iter()
                .map(|(identity, links)| (identity.clone(), Some(links.clone()))),
        );
        Ok(self)
    }

    fn active_extension(&self) -> Option<&str> {
        self.inner.active_extension.as_deref()
    }

    fn lint_configuration(&self) -> &::sql_fun_core::LintConfigurations {
        &self.inner.lint_configuration
    }
    fn apply_creation_group<F>(
        mut self,
        operation: F,
    ) -> Result<AstAndContextPair<Self>, AnalysisError>
    where
        F: FnOnce(Self) -> Result<AstAndContextPair<Self>, AnalysisError>,
    {
        // Stage a sparse child layer. Failed groups discard only their writes;
        // sharing the baseline avoids cloning catalog tries or definition bodies.
        let source_file = self.inner.catalog.sql_source_file.clone();
        let args = self.inner.catalog.args.clone();
        let metadata = self.inner.catalog.metadata.clone();
        let baseline = FrozenBaseContext::from_shared(self.inner.catalog.0);
        self.inner.catalog = WritableCatalog::new(SchemaCatalog::new(
            source_file.clone(),
            &baseline,
            &args,
            &metadata,
        ));
        self.inner.catalog.source = baseline.get_source_path_with_span().cloned();
        let before = self.inner.problems.len();
        let mut result = operation(self)?;
        let context = result.context_mut();
        if context.inner.problems[before..]
            .iter()
            .any(|problem| !matches!(problem, AnalysisProblem::Lint(_)))
        {
            *context.inner.catalog = SchemaCatalog::new(source_file, &baseline, &args, &metadata);
            context.inner.catalog.source = baseline.get_source_path_with_span().cloned();
        }
        Ok(result)
    }
    fn insert_role(&mut self, role: &Role) {
        self.inner.catalog.ownership.insert_role(role);
    }
    fn apply_extension_membership(&mut self, change: &ExtensionMembershipChange) {
        if let Some(OwnershipIdentity::ForeignDataWrapper(id)) = change.member()
            && self
                .inner
                .catalog
                .foreign_data_wrappers
                .by_id(*id)
                .is_none()
        {
            return;
        }
        if let Some(OwnershipIdentity::ForeignServer(id)) = change.member()
            && self.inner.catalog.foreign_servers.by_id(*id).is_none()
        {
            return;
        }
        self.update_extension_dependencies(change);
        self.inner.catalog.apply_extension_membership(change);
    }

    fn publish_language_definition(&mut self, definition: &LanguageDefinition, is_new: bool) {
        self.store_language_definition(definition, is_new);
    }

    fn insert_owned_object(&mut self, definition: &OwnedObjectDefinition) {
        self.inner.catalog.ownership.insert(definition);
    }
    fn apply_alter_owner(self, alteration: &AlterOwner) -> Result<Self, AnalysisError> {
        self.apply_ownership_change(alteration)
    }

    fn apply_role_membership(
        self,
        declaration: &RoleMembershipDeclaration,
    ) -> Result<Self, AnalysisError> {
        Ok(Self::apply_role_membership(self, declaration))
    }

    fn apply_object_privileges(
        self,
        change: &ObjectPrivilegeChange,
    ) -> Result<Self, AnalysisError> {
        Ok(Self::apply_object_privileges(self, change))
    }

    fn resolve_cursor(&self, name: &str) -> Option<&CursorInfo> {
        self.inner.cursors.cursor(name)
    }
    fn bind_cursor(&mut self, name: &str, info: &CursorInfo) {
        self.inner.cursors.bind(name, info);
    }
    fn remove_cursor(&mut self, name: &str) {
        self.inner.cursors.remove(name);
    }
    fn analysis_state(&self) -> &AnalysisState {
        &self.inner.analysis_state
    }
    fn analysis_state_mut(&mut self) -> &mut AnalysisState {
        &mut self.inner.analysis_state
    }

    fn parameter_constraints(&self) -> &ParameterConstraints {
        &self.inner.parameter_constraints
    }

    fn set_parameter_constraints(&mut self, constraints: &ParameterConstraints) {
        self.inner.parameter_constraints = constraints.clone();
    }

    fn retain_catalog(&self) -> FrozenBaseContext {
        FrozenBaseContext::new((*self.inner.catalog).clone())
    }

    fn freeze(self) -> FrozenBaseContext {
        FrozenBaseContext::from_shared(self.inner.catalog.0)
    }

    fn set_search_path(&mut self, search_path: &[SchemaName]) {
        self.inner.catalog.search_path = search_path.to_vec();
    }

    fn set_statement_span(&mut self, statement_span: StringSpan) {
        self.inner.statement_span = statement_span;
        self.inner.catalog.source = Some(SourcePathWithSpan::in_file(
            &self.inner.catalog.sql_source_file,
            statement_span,
        ));
    }

    fn set_source_file(&mut self, source_access_service: Box<dyn SourceAccessService>) {
        self.inner.source_access_service = Some(source_access_service);
    }

    fn apply_create_extension(
        mut self,
        create_extension: &CreateExtension,
    ) -> Result<Self, AnalysisError> {
        let name = create_extension.name();
        if ExtensionInfoRead::extension_exists(&self, name) {
            if !create_extension.if_not_exists() {
                self.report_problem(AnalysisProblem::creation(CreationProblem::named(
                    &FullName::from_local_name(name),
                    "extension",
                    &self.creation_span(),
                )))?;
            }
            return Ok(self);
        }
        self.inner.catalog.dropped_extensions.remove(name);
        self.inner
            .catalog
            .extensions
            .insert(name, create_extension.clone());
        self.inner
            .catalog
            .register_installation_schema(name, create_extension.schema());
        Ok(self)
    }

    fn apply_variable_set(mut self, variable_set: &VariableSet) -> Result<Self, AnalysisError> {
        let name = variable_set.name();
        self.inner
            .catalog
            .variables
            .insert(name, variable_set.value().clone());
        Ok(self)
    }

    fn apply_create_schema(mut self, create_schema: &CreateSchema) -> Result<Self, AnalysisError> {
        let name = create_schema.name();
        if OwnershipInfoRead::schema_definition(&self, name).is_some() {
            if !create_schema.if_not_exists() {
                self.report_problem(AnalysisProblem::creation(CreationProblem::named(
                    &FullName::from_local_name(name),
                    "schema",
                    &self.creation_span(),
                )))?;
            }
            return Ok(self);
        }
        let schema = Schema::from_create_schema(create_schema.clone(), &self);
        self.inner.catalog.schemas.insert(name, Some(schema));
        let identity =
            OwnershipIdentity::named(ObjectKind::SCHEMA, &FullName::from_local_name(name));
        // A reused name begins a new membership history, even in a staged child layer.
        if !self.extension_membership_history(&identity).is_empty() {
            self.inner
                .catalog
                .extension_memberships
                .insert(identity.clone(), Vec::new());
        }
        self.record_extension_member(&identity);
        Ok(self)
    }

    fn apply_comment(mut self, comment: &Comment) -> Result<Self, AnalysisError> {
        let target = comment.target();
        if *comment.object_type() == ObjectKind::SCHEMA {
            let text = comment.comment();
            self.inner.catalog.schema_comments.insert(
                target,
                if text.is_empty() {
                    None
                } else {
                    Some(text.to_owned())
                },
            );
            return Ok(self);
        }
        self.inner.catalog.comments.insert(
            target,
            (*comment.object_type(), String::from(comment.comment())),
        );
        Ok(self)
    }

    fn apply_alter_index(mut self, index: &AlterIndex) -> Result<Self, AnalysisError> {
        if let Some(replacement) = index.replacement() {
            let mut replacement = Index::from_create_index(replacement.clone(), &self);
            let original = index
                .target()
                .index_name()
                .ok_or_else(|| AnalysisError::unexpected_input_error("applicable index target"))?;
            replacement.record_alteration(self.get_source_path_with_span());
            if original != replacement.name() {
                self.apply_index_rename(original, &replacement)?;
            } else {
                self.inner.catalog.store_index(&replacement);
            }
        }
        Ok(self)
    }
    fn apply_create_index(mut self, create_index: &CreateIndex) -> Result<Self, AnalysisError> {
        if !create_index.is_applicable() {
            return Ok(self);
        }
        let name = create_index.name();
        if !self.permits_relation_creation(
            name,
            Kind::index(),
            create_index.if_not_exists(),
            false,
        )? {
            return Ok(self);
        }
        let mut index = create_index.clone();
        if !index.bind_pending_table(&self) {
            return AnalysisError::raise_unexpected_none("index target table");
        }
        index.record_creation(self.get_source_path_with_span());
        self.store_created_index(&Index::from_create_index(index, &self))?;
        Ok(self)
    }
}

#[cfg(test)]
#[rstest::rstest]
#[case::dump("SET search_path TO public, callbacks, pg_catalog;", false, Some(vec!["public", "callbacks", "pg_catalog"]), false)]
#[case::single("SET SESSION search_path = app", false, Some(vec!["app"]), false)]
#[case::local(r#"SET LOCAL search_path TO "$user", "Mi,X", PUBLIC"#, true, Some(vec!["$user", "Mi,X", "public"]), false)]
#[case::quoted("SET search_path TO 'public, callbacks'", false, Some(vec!["public, callbacks"]), false)]
#[case::empty("SET search_path TO ''", false, Some(vec![""]), false)]
#[case::numeric("SET search_path TO 123", false, Some(vec!["123"]), false)]
#[case::default("SET search_path TO DEFAULT", false, None, false)]
#[case::current("SET search_path FROM CURRENT", false, None, true)]
fn search_path_assignment_preserves_schema_context(
    #[case] sql: &str,
    #[case] local: bool,
    #[case] names: Option<Vec<&str>>,
    #[case] current: bool,
) -> testresult::TestResult {
    use crate::{
        CacheContext,
        ast::Dialect,
        context::SearchPathRead,
        parse_statements,
        sem::{SearchPathValue, SemAst},
        test_helpers,
        test_helpers::schema_layer,
    };

    let base = test_helpers::catalog_with_search_path(&["public"]);
    let context = schema_layer(std::path::Path::new("schema.sql"), &base);
    let statement = parse_statements(sql, Dialect::postgres())
        .next()
        .expect("statement")?;
    let (ast, context) =
        SemAst::from_ast(&statement, context, &mut CacheContext::new())?.into_parts();
    let SemAst::SetSearchPath(setting) = ast else {
        panic!("expected search path assignment");
    };
    assert_eq!(setting.is_local(), local);
    match setting.value() {
        SearchPathValue::Names(values) => assert_eq!(*values, names.expect("explicit names")),
        SearchPathValue::Default => assert!(names.is_none() && !current),
        SearchPathValue::Current => assert!(names.is_none() && current),
        SearchPathValue::Reset => panic!("unexpected reset"),
    }
    assert_eq!(context.get_search_path(), base.get_search_path());
    assert_eq!(context.inner.catalog.variables.len(), 0);
    Ok(())
}

#[cfg(test)]
#[test]
fn reset_search_path_preserves_schema_lookup() -> testresult::TestResult {
    use crate::{
        context::{ParseContext, SearchPathRead},
        names::SchemaName,
        sem::{SearchPathValue, SemAst},
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    let mut context = ownership_context();
    let path = [SchemaName::from("app")];
    context.set_search_path(&path);
    let context = apply_ownership_sql(context, "CREATE TABLE app.items (id int4)")?.into_context();
    let (ast, context) = apply_ownership_sql(context, "RESET search_path;")?.into_parts();
    let SemAst::SetSearchPath(setting) = ast else {
        panic!("expected search path reset");
    };
    assert!(!setting.is_local());
    assert_eq!(setting.value(), &SearchPathValue::Reset);
    assert_eq!(context.get_search_path(), path);
    assert!(context.inner.catalog.variables.is_empty());
    let context = apply_ownership_sql(context, "SELECT id FROM items")?.into_context();
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    Ok(())
}

#[cfg(test)]
mod test_index_provenance {
    use std::path::Path;

    use crate::{
        context::{IndexInfoRead, ParseContext},
        names::FullName,
        test_helpers::{apply_located_ownership_sql, ownership_context, schema_layer},
    };

    #[test]
    fn catalog_layers_keep_creation_and_only_applied_alterations() -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let base = schema_layer(Path::new("base.sql"), &inventory);
        let table = "CREATE TABLE public.items (id int4)";
        let create = "CREATE INDEX by_id ON public.items(id)";
        let set = "ALTER INDEX public.by_id SET (fillfactor = 80)";
        let base_sql = format!("{table};\n{create};\n{set};");
        let base = apply_located_ownership_sql(base, &base_sql, table)?;
        let base = apply_located_ownership_sql(base, &base_sql, create)?;
        let base = apply_located_ownership_sql(base, &base_sql, set)?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let base = base.freeze();

        let child = schema_layer(Path::new("child.sql"), &base);
        let rename = "ALTER INDEX public.by_id RENAME TO renamed";
        let reject = "ALTER INDEX public.renamed SET (fillfactor = 1)";
        let skip = "ALTER INDEX IF EXISTS public.by_id RESET (fillfactor)";
        let rename_column = "ALTER TABLE public.items RENAME COLUMN id TO item_id";
        let child_sql = format!("-- café\n{rename};\n{reject};\n{skip};\n{rename_column};");
        let child = apply_located_ownership_sql(child, &child_sql, rename)?;
        let child = apply_located_ownership_sql(child, &child_sql, reject)?;
        let child = apply_located_ownership_sql(child, &child_sql, skip)?;
        let child = apply_located_ownership_sql(child, &child_sql, rename_column)?;
        assert_eq!(child.problems().len(), 1, "{:?}", child.problems());

        let original = FullName::with_schema("public", "by_id");
        assert!(child.get_index_impl(&original).is_none());
        let parent_index = base.get_index_impl(&original).expect("inherited index");
        assert_eq!(parent_index.applied_alter_locations().len(), 1);

        let effective = child
            .get_index_impl(&FullName::with_schema("public", "renamed"))
            .expect("renamed index");
        let creation = effective.creation_location().expect("creation location");
        assert_eq!(creation.source_path(), Path::new("base.sql"));
        assert_eq!(creation.span().offset(), table.len() + 2);
        assert_eq!(creation.span().len(), create.len());
        assert!(effective.alter_history_complete());
        let [first, second] = effective.applied_alter_locations() else {
            panic!("expected the storage alteration and rename");
        };
        assert_eq!(first.source_path(), Path::new("base.sql"));
        assert_eq!(first.span().offset(), table.len() + create.len() + 4);
        assert_eq!(first.span().len(), set.len());
        assert_eq!(second.source_path(), Path::new("child.sql"));
        assert_eq!(second.span().offset(), "-- café\n".len());
        assert_eq!(second.span().len(), rename.len());
        Ok(())
    }
}

#[cfg(test)]
mod test_extension_record {
    use crate::{
        context::ParseContext,
        sem::CreateExtension,
        test_helpers::{TestParseContext, schema_layer},
    };
    use std::path::Path;

    #[test]
    fn create_extension_records_the_name_without_loading_an_extension_file()
    -> testresult::TestResult {
        let root = TestParseContext::default().freeze();
        let extension = CreateExtension::from_name("not_installed_by_this_operation");
        let context =
            schema_layer(Path::new("extension.sql"), &root).apply_create_extension(&extension)?;

        assert_eq!(
            context
                .inner
                .catalog
                .extensions
                .get(extension.name())
                .expect("local extension record")
                .name(),
            extension.name()
        );
        assert!(context.problems().is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod test_freeze {
    use crate::{
        StringSpan,
        context::{
            BaseParseContext, GetSourcePathWithSpanOpt, ParseContext, SearchPathRead,
            TableInfoWrite,
        },
        names::{ColumnName, SchemaName},
        test_helpers,
        test_helpers::schema_layer,
    };
    use std::path::Path;

    #[test]
    fn consuming_freeze_keeps_definitions_and_provenance_and_drops_source_service()
    -> testresult::TestResult {
        let base = test_helpers::empty_base();
        let mut context = schema_layer(Path::new("parent.sql"), &base);
        let statement_span = StringSpan::new(12, 24);
        context.set_statement_span(statement_span);
        let table = test_helpers::table_with_id();
        context = context.apply_create_table(&table)?;
        let source_lifetime = test_helpers::attach_local_source(&mut context);

        let frozen = context.freeze();

        assert!(source_lifetime.upgrade().is_none());
        assert!(
            frozen
                .get_table(table.name())
                .expect("frozen table")
                .has_column(&ColumnName::from("id"))
        );
        assert!(base.get_table(table.name()).is_none());
        assert_eq!(frozen.get_source_file_path(), Some(Path::new("parent.sql")));
        let source = frozen.get_source_path_with_span().expect("last provenance");
        assert_eq!(source.source_path(), Path::new("parent.sql"));
        assert_eq!(source.span().seek_pos(), statement_span.seek_pos());
        assert_eq!(source.span().len(), statement_span.len());
        Ok(())
    }

    #[test]
    fn staged_catalog_shares_source_path_with_frozen_parent() -> testresult::TestResult {
        use crate::{AstAndContextPair, sem::SemAst};

        let base = test_helpers::empty_base();
        let mut context = schema_layer(Path::new("shared.sql"), &base);
        context.set_statement_span(StringSpan::new(0, 12));
        let table = test_helpers::table_with_id();
        let staged = context.apply_creation_group(|mut layer| {
            let previous = layer.inner.catalog.source.clone().expect("parent source");
            layer.set_statement_span(StringSpan::new(16, 11));
            let next = layer.inner.catalog.source.as_ref().expect("child source");
            assert!(std::ptr::eq(previous.source_path(), next.source_path()));
            assert_ne!(previous.span().offset(), next.span().offset());
            Ok(AstAndContextPair::new(SemAst::CreateTable(table), layer))
        })?;
        let frozen = staged.into_context().freeze();
        assert_eq!(frozen.get_source_file_path(), Some(Path::new("shared.sql")));
        assert_eq!(
            frozen
                .get_source_path_with_span()
                .expect("frozen source")
                .span()
                .offset(),
            16,
        );
        Ok(())
    }

    #[test]
    fn child_alteration_leaves_shared_parent_and_sibling_unchanged() -> testresult::TestResult {
        let base = test_helpers::empty_base();
        let table = test_helpers::table_with_key_candidates();
        let parent = schema_layer(Path::new("parent.sql"), &base)
            .apply_create_table(&table)?
            .freeze();
        let mut left = schema_layer(Path::new("left.sql"), &parent);
        let right = schema_layer(Path::new("right.sql"), &parent);
        left.set_search_path(&[SchemaName::from("left")]);
        left.apply_alter_table(&test_helpers::add_primary_key(&table, "other_id"))?;
        let left = left.freeze();
        let right = right.freeze();

        let left_column = ColumnName::from("other_id");
        let left_table = left.get_table(table.name()).expect("left table");
        let right_table = right.get_table(table.name()).expect("right table");
        let parent_table = parent.get_table(table.name()).expect("parent table");
        assert_eq!(left_table.primary_key_columns(), vec![&left_column]);
        assert!(right_table.primary_key_columns().is_empty());
        assert!(parent_table.primary_key_columns().is_empty());
        assert_eq!(left.get_default_schema(), Some(SchemaName::from("left")));
        assert_eq!(right.get_default_schema(), Some(SchemaName::from("public")));
        assert_eq!(
            parent.get_default_schema(),
            Some(SchemaName::from("public"))
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_search_path {
    use crate::{
        context::{BaseParseContext, ParseContext, SearchPathRead},
        names::{FullName, SchemaName},
        test_helpers,
        test_helpers::schema_layer,
    };
    use std::path::Path;

    #[rstest::rstest]
    #[case::implicit_catalog_first(&["public", "app"], None, Some("pg_catalog"))]
    #[case::explicit_catalog_last(&["app", "pg_catalog"], None, Some("app"))]
    #[case::explicit_catalog_first(&["pg_catalog", "app"], None, Some("pg_catalog"))]
    #[case::configured_order(&["app", "public", "pg_catalog"], None, Some("app"))]
    #[case::qualified_outside_path(&["app"], Some("public"), Some("public"))]
    #[case::qualified_catalog(&["app"], Some("pg_catalog"), Some("pg_catalog"))]
    #[case::empty_path(&[], None, Some("pg_catalog"))]
    #[case::missing_qualified_name(&["public"], Some("missing"), None)]
    fn search_path_respects_qualification_and_catalog_precedence(
        #[case] search_path: &[&str],
        #[case] qualifier: Option<&str>,
        #[case] expected_schema: Option<&str>,
    ) {
        let mut context = schema_layer(
            Path::new("schema.sql"),
            &test_helpers::catalog_with_search_path(&["public"]),
        );
        context.set_search_path(&test_helpers::search_path(search_path));
        let name = if let Some(schema) = qualifier {
            FullName::with_schema(schema, "item")
        } else {
            FullName::from_local_name("item")
        };
        let expected_name = expected_schema.map(|schema| FullName::with_schema(schema, "item"));

        assert_eq!(
            if let Some(ty) = context.get_type(&name) {
                ty.full_name()
            } else {
                None
            },
            expected_name.as_ref()
        );
        let overloads = context.get_function_by_name(&name);
        let return_name = if let Some(overloads) = overloads.as_ref()
            && let Some(overload) = overloads.get_at(0)
            && let Some(ret_type) = overload.ret_type().as_ref()
        {
            ret_type.full_name()
        } else {
            None
        };
        assert_eq!(return_name, expected_name.as_ref());
        assert_eq!(
            context.resolve_function_name_with_search_path(&name),
            expected_name.unwrap_or(name)
        );
    }

    #[test]
    fn nested_contexts_keep_their_own_search_paths() {
        let parent = schema_layer(
            Path::new("parent.sql"),
            &test_helpers::catalog_with_search_path(&["public", "pg_catalog"]),
        )
        .freeze();
        let mut child = schema_layer(Path::new("child.sql"), &parent);
        assert_eq!(child.get_search_path(), parent.get_search_path());
        child.set_search_path(&test_helpers::search_path(&["app", "pg_catalog"]));
        let child = child.freeze();
        let mut descendant = schema_layer(Path::new("descendant.sql"), &child);
        assert_eq!(descendant.get_search_path(), child.get_search_path());
        descendant.set_search_path(&[]);

        let name = FullName::from_local_name("item");
        assert!(descendant.get_search_path().is_empty());
        assert_eq!(descendant.get_default_schema(), None);
        assert_eq!(
            if let Some(ty) = descendant.get_type(&name) {
                ty.full_name()
            } else {
                None
            },
            Some(&FullName::with_schema("pg_catalog", "item"))
        );
        assert_eq!(
            child.get_search_path(),
            test_helpers::search_path(&["app", "pg_catalog"])
        );
        assert_eq!(child.get_default_schema(), Some(SchemaName::from("app")));
        assert_eq!(
            if let Some(ty) = child.get_type(&name) {
                ty.full_name()
            } else {
                None
            },
            Some(&FullName::with_schema("app", "item"))
        );
        assert_eq!(
            parent.get_search_path(),
            test_helpers::search_path(&["public", "pg_catalog"])
        );
        assert_eq!(
            parent.get_default_schema(),
            Some(SchemaName::from("public"))
        );
        assert_eq!(
            if let Some(ty) = parent.get_type(&name) {
                ty.full_name()
            } else {
                None
            },
            Some(&FullName::with_schema("public", "item"))
        );
    }
}

impl ConflictInfoRead for SchemaCatalog {
    fn database_collation(&self) -> Option<&DatabaseCollation> {
        self.base.database_collation()
    }
    fn collation_definition(&self, name: &FullName) -> Option<&CollationDefinition> {
        self.collations.lookup(name, &self.base)
    }
    fn operator_class_definition(
        &self,
        name: &FullName,
        method: &str,
    ) -> Option<&OperatorClassDefinition> {
        if let Some((_, class)) = self
            .operator_classes
            .iter()
            .find(|(key, class)| key == name && class.access_method() == method)
        {
            Some(class)
        } else {
            if self
                .removed_operator_classes
                .contains(&(name.clone(), method.to_owned()))
            {
                None
            } else {
                self.base.operator_class_definition(name, method)
            }
        }
    }
    fn lookup_sqlite_collation(&self, name: &FullName) -> CatalogNameLookup {
        self.base.lookup_sqlite_collation(name)
    }
    fn lookup_collation(&self, name: &FullName) -> CatalogNameLookup {
        conflict_masters_lookup_collation(self, name)
    }
    fn lookup_operator_class(&self, name: &FullName, access_method: &str) -> CatalogNameLookup {
        conflict_masters_lookup_operator_class(self, name, access_method)
    }
    fn infer_conflict_arbiters(
        &self,
        table: &NamesTableName,
        conflict: &InsertConflict,
    ) -> Result<ConflictArbiterInference, AnalysisError> {
        infer_from_catalog(self, table, conflict)
    }
}

impl crate::context::ViewInsertInfoRead for SchemaCatalog {
    fn view_insert_support(&self, view: &FullName) -> Option<&ViewInsertSupport> {
        self.base.view_insert_support(view)
    }
}

impl crate::context::ViewUpdateInfoRead for SchemaCatalog {
    fn view_update_support(&self, view: &FullName) -> Option<&ViewUpdateSupport> {
        self.base.view_update_support(view)
    }
}

impl crate::context::ViewDeleteInfoRead for SchemaCatalog {
    fn view_delete_support(&self, _view: &FullName) -> ViewDeleteSupport {
        todo!("catalog deletable views, INSTEAD OF DELETE triggers and rules")
    }
}

impl crate::context::ViewMergeInfoRead for SchemaCatalog {
    fn view_merge_support(&self, _view: &FullName) -> ViewMergeSupport {
        todo!("catalog MERGE-eligible views, rules, triggers and action columns")
    }
}

impl SchemaFileContext {
    fn insert_cast(&mut self, source: TypeReference, target: TypeReference, cast: Cast) {
        self.inner
            .catalog
            .casts
            .entry(source)
            .or_default()
            .insert(target, Some(cast));
    }
}
#[cfg(test)]
impl SchemaFileContext {
    pub(crate) fn set_test_cast(
        &mut self,
        source: &TypeReference,
        target: &TypeReference,
        cast: CastDefinition,
    ) {
        self.insert_cast(
            source.bind_if_known(self),
            target.bind_if_known(self),
            cast.into(),
        );
    }

    pub(crate) fn set_test_operator(&mut self, name: &str, operator: Operator) {
        let name = OperatorName::from_parts(Some("pg_catalog"), name).to_name_string();
        let catalog = &mut self.inner.catalog;
        let operators = match operator.kind() {
            OperatorKind::Binary => &mut catalog.binary_operators,
            OperatorKind::LeftUnary => &mut catalog.left_unary_operators,
            OperatorKind::RightUnary => &mut catalog.right_unary_operators,
        };
        operators.insert(&name, operator);
    }
}
