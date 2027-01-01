mod aggregate_info;
mod builtin_casts;
mod builtin_fun;
mod builtin_ope;
#[cfg(test)]
mod test_metadata;

#[cfg(test)]
use crate::context::CollationCatalog;
#[cfg(test)]
use crate::context::ExtensionCatalog;
#[cfg(test)]
use crate::context::LargeObjectCatalog;
#[cfg(test)]
use crate::context::OperatorCatalog;
#[cfg(test)]
use crate::context::RoutineCatalog;
#[cfg(test)]
use crate::context::{
    EventTriggerCatalog, MappingCatalog, RuleCatalog, TransformCatalog, TriggerCatalog,
};
#[cfg(test)]
use crate::sem::ViewDropCause;

use crate::{
    catalog_objects::{
        AccessMethod, ForeignDataWrapper, ForeignTable, Language, LargeObject, Rule,
        TextSearchConfiguration, TextSearchDictionary, Transform, UserMapping,
    },
    context::{
        CollationBinding, DeletedCatalogBinding, DependencyIdentity, EventTriggerBinding,
        ExtensionBinding, ForeignDataWrapperBinding, ForeignDataWrapperId, ForeignServerBinding,
        ForeignServerId, ForeignTableBinding, FrozenCatalogAccess, FrozenPendingSqliteForeignKeys,
        InternalTriggerIdentity, LanguageBinding, OperatorClassBinding, OperatorFamilyBinding,
        OperatorRecord, RoutineCandidates, RoutineDeletion, RoutineEntry, RoutineKey, RuleBinding,
        RuleId, TransformBinding, TransformId, TriggerBinding, TriggerId, TriggerInventoryMember,
        TriggerInventoryScope, dependency::DependencyRegistration, object_info, table_info,
        type_info,
    },
    sem::{
        ActivationMode, DefaultConversionKey, ExtensionMembershipChange, ForeignTableId, IndexId,
        ObjectPrivilegeDeclaration, RuleIdentity, SamplingMethodLookup, SequenceId, TableId,
        TextSearchConfigurationId, TextSearchDictionaryId, TransformIdentity, UserMappingIdentity,
        ViewId,
    },
};

pub use self::{
    builtin_casts::PgBuiltinCasts, builtin_fun::PgBuiltInFunctions, builtin_ope::PgBuiltinOperators,
};
use crate::catalog_objects::CollationId;

use crate::catalog_objects::{Tablespace, TablespaceId};

use crate::{
    context::{
        ExtensionDefinition, ExtensionId, NamedCatalogKind, SchemaMember,
        schema_file_context::layered_map::{OperatorFamilyCatalog, TablespaceCatalog},
    },
    sem::{OperatorKind, OwnershipIdentity},
};

use crate::{
    TrieMap,
    ast::{Dialect, ObjectKind},
    catalog_objects::{
        Cast, Collation, Conversion, EventTrigger, EventTriggerId, Function, Index, Operator,
        OperatorClass, OperatorFamily, Role, Schema, Sequence, Table, TextSearchParser,
        TextSearchTemplate, Trigger, Type, View,
    },
    context::{
        BaseParseContext, ConflictMasters, FunctionInfoRead, GetSourcePathWithSpanOpt,
        IndexInfoRead, OperatorInfoRead, OperatorRegistration, OperatorSignatureVisitor, RoutineId,
        SearchPathRead, SequenceInfoRead, TableInfoRead, TextSearchParserDeletion,
        TextSearchTemplateDeletion, TypeId, TypeInfoRead, ViewInfoRead,
        base_context::aggregate_info::builtin_aggregate,
        operator_family_info::RegistrationIndex,
        operator_info::OperatorIdentities,
        ownership::ConfiguredRoles,
        type_info::{GeneratedArrayNames, TypeMap},
    },
    names::{FullName, OperatorName, SchemaName, TableName},
    sem::{
        AnalysisError, CatalogNameLookup, ConflictArbiterInference, ConversionId,
        DatabaseCollation, FunctionOverloadCollection, InsertConflict, Kind, OperatorClassId,
        OperatorFamilyId, OperatorFamilyKey, OperatorId, OperatorIdentity, OperatorLinks,
        OverloadVariant, OwnedObjectDefinition, PhysicalTypeLayout, SourcePathWithSpan,
        TextSearchParserId, TextSearchTemplateId, TriggerIdentity, TypeCategory as SemTypeCategory,
        TypeDefinition, TypeReference, TypeStorage, ViewDeleteSupport, ViewInsertSupport,
        ViewMergeSupport, ViewUpdateSupport, infer_from_catalog, load_operator_families,
        lookup_collation as conflict_masters_lookup_collation,
        lookup_operator_class as conflict_masters_lookup_operator_class, model_definitions,
    },
};
use ::serde::de::DeserializeOwned;
use ::sql_fun_core::{PostgresBuiltinPaths, SqlFunArgs, SqlFunMetadata};
use std::{fs::File, io::BufReader, path::Path};

/// Builtin schema information initialized from the selected metadata.
#[derive(Debug)]
pub struct BaseContext {
    bootstrap_schemas: std::collections::HashMap<String, Schema>,
    configured_roles: ConfiguredRoles,
    context_args: SqlFunArgs,
    metadata: SqlFunMetadata,
    types: TypeMap,
    array_names: GeneratedArrayNames,
    binary_ordered_types: std::collections::HashSet<FullName>,
    casts: std::collections::HashMap<TypeReference, std::collections::HashMap<TypeReference, Cast>>,
    binary_operators: TrieMap<Operator>,
    left_unary_operators: TrieMap<Operator>,
    right_unary_operators: TrieMap<Operator>,
    operator_ids: OperatorIdentities,
    search_path: Vec<SchemaName>,
    functions: PgBuiltInFunctions,
    masters: ConflictMasters,
    registration_index: RegistrationIndex,
    operator_families: OperatorFamilyCatalog,
    catalog_metadata: CatalogMetadata,
    tablespaces: TablespaceCatalog,
}

#[derive(Debug, Default, serde::Deserialize)]
struct CatalogMetadata {
    #[serde(default)]
    scope: serde_json::Value,
    #[serde(default)]
    exclusion_capabilities: std::collections::HashMap<String, Option<bool>>,
}

impl CatalogMetadata {
    fn bootstrap_schemas(&self, dialect: Dialect) -> std::collections::HashMap<String, Schema> {
        if dialect != Dialect::postgres() {
            return Default::default();
        }
        let names: &[&str] = match self.scope.as_str() {
            Some("bootstrap-pg_catalog-and-information_schema") => {
                &["pg_catalog", "pg_toast", "information_schema"]
            }
            _ => &["pg_catalog", "pg_toast"],
        };
        names
            .iter()
            .map(|&name| (name.to_owned(), Schema::bootstrap()))
            .collect()
    }
}

#[cfg(test)]
mod test_catalog_metadata {
    use crate::{ast::Dialect, context::base_context::CatalogMetadata};

    #[rstest::rstest]
    #[case::missing("{}")]
    #[case::unknown(r#"{"scope":"custom"}"#)]
    fn keeps_only_pinned_schemas_without_builtin_scope(#[case] json: &str) {
        let metadata: CatalogMetadata = serde_json::from_str(json).unwrap();
        let schemas = metadata.bootstrap_schemas(Dialect::postgres());
        assert!(schemas.contains_key("pg_catalog"));
        assert!(schemas.contains_key("pg_toast"));
        assert!(!schemas.contains_key("information_schema"));
    }
}

#[derive(serde::Deserialize)]
struct BuiltinTypeInfo {
    schema: String,
    name: String,
    #[serde(default)]
    category: Option<SemTypeCategory>,
    #[serde(deserialize_with = "crate::sem::deserialize_collatable")]
    collatable: Option<bool>,
    length: Option<i16>,
    alignment: Option<char>,
    by_value: Option<bool>,
    array_name: Option<BuiltinTypeName>,
    alterable_base: Option<bool>,
    storage: Option<TypeStorage>,
}

#[derive(serde::Deserialize)]
struct BuiltinTypeName {
    schema: String,
    name: String,
}

#[derive(Debug, Default)]
struct BuiltinTypes {
    definitions: TrieMap<Type>,
    array_names: Vec<(FullName, FullName)>,
}

#[cfg(test)]
mod builtin_type_info_tests {
    use crate::context::base_context::BuiltinTypeInfo;

    #[rstest::rstest]
    #[case::missing_schema(r#"{"name":"text","collatable":true}"#)]
    #[case::null_schema(r#"{"schema":null,"name":"text","collatable":true}"#)]
    #[case::missing_fact(r#"{"schema":"pg_catalog","name":"text"}"#)]
    #[case::invalid_fact(r#"{"schema":"pg_catalog","name":"text","collatable":"true"}"#)]
    fn invalid_required_fields_fail(#[case] json: &str) {
        assert!(serde_json::from_str::<BuiltinTypeInfo>(json).is_err());
    }
}

impl From<&BuiltinTypeInfo> for TypeDefinition {
    fn from(info: &BuiltinTypeInfo) -> Self {
        let name = FullName::with_schema(&info.schema, &info.name);
        let definition = Self::builtin_with_category(&name, info.category, info.collatable)
            .with_builtin_alterability(info.alterable_base)
            .with_storage(info.storage);
        if let (Some(length), Some(alignment), Some(by_value)) =
            (info.length, info.alignment, info.by_value)
        {
            definition.with_physical_layout(PhysicalTypeLayout::new(length, alignment, by_value))
        } else {
            definition
        }
    }
}

#[cfg(test)]
mod builtin_type_conversion_tests {
    use crate::{
        context::{TypeInfoRead, base_context::BuiltinTypeInfo},
        names::FullName,
        sem::{TypeDefinition, TypeReference},
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    #[case::yes("true", Some(true))]
    #[case::no("false", Some(false))]
    #[case::undefined("null", None)]
    fn retains_required_nullable_fact_and_qualified_identity(
        #[case] value: &str,
        #[case] expected: Option<bool>,
    ) {
        let json = format!(
            r#"{{"schema":"Odd.Schema","name":"_Type 雪","category":null,"collatable":{value}}}"#
        );
        let record: BuiltinTypeInfo = serde_json::from_str(&json).unwrap();
        let definition = TypeDefinition::from(&record);
        let reference = TypeReference::dynamic(&definition);
        let context = TestParseContext::default();
        assert_eq!(reference.collation_capability(&context), expected);
        assert_eq!(
            definition.full_name(),
            Some(&FullName::with_schema("Odd.Schema", "_Type 雪"))
        );
    }
    #[rstest::rstest]
    #[case::seventeen("17")]
    #[case::eighteen("18")]
    fn committed_catalogs_survive_loading_and_lookup(#[case] version: &str) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../sql-fun-home/postgres")
            .join(version)
            .join("pg_type.json");
        let catalog = std::fs::read_to_string(path).unwrap();
        let records: Vec<BuiltinTypeInfo> = serde_json::from_str(&catalog).unwrap();
        assert!(!records.is_empty());
        let mut context = TestParseContext::default();
        for record in records {
            assert!(
                record.category.is_some(),
                "defined builtin: {}",
                record.name
            );
            let definition = TypeDefinition::from(&record);
            assert!(
                definition.physical_layout().is_some(),
                "defined builtin: {}",
                record.name
            );
            let name = FullName::with_schema(&record.schema, &record.name);
            context.set_get_type_impl_result(&name, &definition);
            for lookup in [name, FullName::from_local_name(&record.name)] {
                let loaded = context.get_type(&lookup).expect("type lookup");
                assert_eq!(loaded.category(&context), record.category);
                assert_eq!(
                    TypeReference::concrete_type_ref(&lookup, false).collation_capability(&context),
                    record.collatable,
                );
                let json = serde_json::to_string(loaded).unwrap();
                let restored: TypeDefinition = serde_json::from_str(&json).unwrap();
                assert_eq!(restored, definition);
                assert_eq!(restored.category(&context), record.category);
            }
        }
    }

    #[rstest::rstest]
    #[case::shell(
        r#"{"schema":"pg_catalog","collatable":null,"name":"custom","category":null}"#,
        None
    )]
    #[case::custom(
        r#"{"schema":"pg_catalog","collatable":null,"name":"custom","category":"!"}"#,
        Some('!')
    )]
    #[case::unknown(
        r#"{"schema":"pg_catalog","collatable":null,"name":"unknown","category":"X"}"#,
        Some('X')
    )]
    fn preserves_available_and_missing_information(
        #[case] json: &str,
        #[case] expected: Option<char>,
    ) {
        let record: BuiltinTypeInfo = serde_json::from_str(json).unwrap();
        let definition = TypeDefinition::from(&record);
        let context = TestParseContext::default();
        assert_eq!(
            definition
                .category(&context)
                .map(crate::sem::TypeCategory::code),
            expected
        );
        let json = serde_json::to_string(&definition).unwrap();
        let restored: TypeDefinition = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.category(&context), definition.category(&context));
    }
}

impl BaseContext {
    /// Initialize builtin schema information with the caller's selected metadata.
    ///
    /// The metadata is retained for semantic analysis; this constructor does not
    /// reload the metadata file or select a datasource.
    ///
    /// # Errors
    ///
    /// Returns an error if builtin definitions or their configuration cannot be loaded.
    pub fn new(
        context_args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
    ) -> Result<Self, AnalysisError> {
        let paths = PostgresBuiltinPaths::try_from_args(context_args, metadata)?;
        let builtin_functions = paths.functions()?;
        let function_details = paths.function_details()?;
        let builtin_type_data = Self::load_builtin_types(&paths)?;
        let mut types = TypeMap::default();
        for (_, definition) in builtin_type_data.definitions.iter() {
            if let Some(name) = definition.full_name() {
                types.store_definition(name, definition.clone());
            }
        }
        let search_path = Self::setup_search_path(context_args, metadata)?;
        let functions = PgBuiltInFunctions::load_from(builtin_functions, function_details)?;
        let mut operator_ids = OperatorIdentities::default();
        let binary_operators =
            PgBuiltinOperators::load_binary(paths.binary_operators()?, &types, &mut operator_ids)?;
        let left_unary_operators =
            PgBuiltinOperators::load_left_unary(paths.left_unary_operators()?, &types)?;
        let right_unary_operators = PgBuiltinOperators::load_right_unary(
            paths.right_unary_operators()?,
            &types,
            &mut operator_ids,
        )?;
        let masters = if Dialect::from(metadata) == Dialect::sqlite() {
            ConflictMasters::sqlite()
        } else {
            ConflictMasters::load(&paths.collations()?, &paths.operator_classes()?)?
        };

        let family_seeds = if Dialect::from(metadata) == Dialect::sqlite() {
            Default::default()
        } else {
            load_operator_families(&paths.operator_families()?, |reference| {
                types.bind_signature_reference(reference)
            })?
        };

        let mut operator_families = OperatorFamilyCatalog::default();
        let mut registration_index = RegistrationIndex::default();
        for mut family in family_seeds.into_values() {
            let method = family.key().method().to_owned();
            family.bind_classes(&|name| masters.operator_class(name, &method)?.id());
            family.bind_operators(&|identity| operator_ids.id(identity));
            registration_index.insert(&family);
            operator_families.store(family);
        }

        let (casts, binary_ordered_types) = PgBuiltinCasts::load(paths.casts()?, &masters)?;
        let catalog_metadata: CatalogMetadata = paths
            .catalog_metadata()
            .map(deserialize_from_path)
            .transpose()?
            .unwrap_or_default();
        let mut array_names = GeneratedArrayNames::default();
        for (alias, scalar) in builtin_type_data.array_names {
            if let Some(id) = types.effective_id(&scalar) {
                array_names.insert(id, alias);
            }
        }
        let casts = casts
            .iter()
            .map(|(source, targets)| {
                let source = types.bind(TypeReference::from_master_type_name(&source));
                let targets = targets
                    .iter()
                    .map(|(target, definition)| {
                        (
                            types.bind(TypeReference::from_master_type_name(&target)),
                            definition.clone(),
                        )
                    })
                    .collect();
                (source, targets)
            })
            .collect();
        Ok(Self {
            bootstrap_schemas: catalog_metadata.bootstrap_schemas(Dialect::from(metadata)),
            tablespaces: if Dialect::from(metadata) == Dialect::postgres() {
                TablespaceCatalog::postgres_builtins()
            } else {
                TablespaceCatalog::default()
            },
            configured_roles: metadata.into(),
            context_args: context_args.clone(),
            metadata: metadata.clone(),
            functions,
            masters,
            registration_index,
            operator_families,
            catalog_metadata,
            types,
            array_names,
            binary_ordered_types,
            casts,
            binary_operators,
            left_unary_operators,
            right_unary_operators,
            operator_ids,
            search_path,
        })
    }
}

#[cfg(test)]
mod test_required_masters {

    use crate::{ast::Dialect, test_helpers};

    #[test]
    fn postgres_base_requires_masters() {
        let error = test_helpers::base_without_masters(Dialect::postgres())
            .unwrap_err()
            .to_string();
        assert!(error.contains("collations.json"), "{error}");
    }
}

impl BaseContext {
    /// Declare a connection-local SQLite collation without opening a connection.
    ///
    /// # Errors
    /// Returns an error for a non-SQLite context or an invalid name.
    pub fn declare_sqlite_collation(&mut self, name: &str) -> Result<(), AnalysisError> {
        self.masters.declare_sqlite_collation(name)
    }

    fn load_builtin_types(paths: &PostgresBuiltinPaths) -> Result<BuiltinTypes, AnalysisError> {
        Self::read_builtin_types(&paths.types()?)
    }

    fn read_builtin_types(builtin_types_path: &Path) -> Result<BuiltinTypes, AnalysisError> {
        let builtin_types: Vec<BuiltinTypeInfo> = serde_json::from_reader(BufReader::new(
            File::open(builtin_types_path)?,
        ))
        .map_err(|error| {
            AnalysisError::unexpected_input_error(&format!(
                "invalid type catalog {}: {error}",
                builtin_types_path.display()
            ))
        })?;
        let mut builtin_type_data = BuiltinTypes::default();
        for builtin_type in builtin_types {
            if builtin_type.schema.is_empty()
                || builtin_type.name.is_empty()
                || builtin_type.schema.contains('\0')
                || builtin_type.name.contains('\0')
            {
                return Err(AnalysisError::unexpected_input_error(&format!(
                    "invalid type identity in {}",
                    builtin_types_path.display()
                )));
            }
            let type_definition = Type::new(&TypeDefinition::from(&builtin_type), None);
            let full_name = type_definition.full_name().expect("catalog type identity");
            if builtin_type_data
                .definitions
                .get(&full_name.to_string())
                .is_some()
            {
                return Err(AnalysisError::unexpected_input_error(&format!(
                    "duplicate type {full_name} in {}",
                    builtin_types_path.display()
                )));
            }
            if let Some(array) = builtin_type.array_name {
                let alias = FullName::with_schema(&array.schema, &array.name);
                builtin_type_data
                    .array_names
                    .push((alias, full_name.clone()));
            }
            builtin_type_data
                .definitions
                .insert(&full_name.to_string(), type_definition);
        }
        Ok(builtin_type_data)
    }
}

#[cfg(test)]
mod read_builtin_types_tests {
    use crate::{
        context::base_context::BaseContext, names::FullName, test_helpers,
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    #[case::empty_schema(r#"[{"schema":"","name":"text","collatable":true}]"#)]
    #[case::empty_name(r#"[{"schema":"public","name":"","collatable":true}]"#)]
    #[case::nul_name(r#"[{"schema":"public","name":"a\u0000b","collatable":true}]"#)]
    #[case::duplicate(r#"[{"schema":"public","name":"custom","collatable":true},{"schema":"public","name":"custom","collatable":false}]"#)]
    fn invalid_catalog_reports_its_path(#[case] json: &str) {
        let fixture = test_helpers::TypeCatalog::new(json);
        let error = BaseContext::read_builtin_types(fixture.path()).unwrap_err();
        assert!(error.to_string().contains(fixture.path().to_str().unwrap()));
    }

    #[test]
    fn same_local_names_retain_separate_qualified_facts() {
        let fixture = test_helpers::TypeCatalog::new(
            r#"[
            {"schema":"one","name":"custom","collatable":true},
            {"schema":"two","name":"custom","collatable":false}
        ]"#,
        );
        let types = BaseContext::read_builtin_types(fixture.path()).unwrap();
        let context = TestParseContext::default();
        for (schema, expected) in [("one", true), ("two", false)] {
            let name = FullName::with_schema(schema, "custom");
            let loaded = types.definitions.get(&name.to_string()).unwrap();
            assert!(loaded.creation_location(|_| None).is_none());
            assert_eq!(
                loaded.collation_capability_in(&context, &mut Default::default()),
                Some(expected)
            );
        }
    }
}

impl BaseContext {
    fn setup_search_path(
        context_args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
    ) -> Result<Vec<SchemaName>, AnalysisError> {
        let search_path = context_args
            .postgres_search_path(metadata)?
            .into_iter()
            .map(|v| SchemaName::from(&v))
            .collect();
        Ok(search_path)
    }
}

impl TypeInfoRead for BaseContext {
    fn type_creation_location(&self, name: &FullName) -> Option<&SourcePathWithSpan> {
        type_info::type_creation_location(self, name)
    }

    fn frozen_type_entry(&self, _access: FrozenCatalogAccess, name: &FullName) -> Option<&Type> {
        self.types.get(name)
    }

    fn type_id_impl(&self, name: &FullName) -> Option<TypeId> {
        self.types.effective_id(name)
    }

    fn type_declaration_impl(&self, id: TypeId) -> Option<(&FullName, &Type)> {
        self.types.declaration(id)
    }

    fn local_type_references(&self) -> Vec<TypeReference> {
        self.type_references()
    }

    fn type_references(&self) -> Vec<TypeReference> {
        self.types.cast_candidates().collect()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        if Dialect::from(&self.metadata) != Dialect::postgres() {
            return None;
        }
        self.types.definition_named(name)?;
        Some(self.masters.type_ordered(name) || self.binary_ordered_types.contains(name))
    }
    fn get_type_impl(&self, key: &FullName) -> Option<&Type> {
        tracing::info!("get type {key}");
        self.types.definition_named(key)
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        Some(TypeReference::bound(
            self.array_names.element_id(key)?,
            true,
        ))
    }

    fn generated_array_name_impl(&self, element: TypeId) -> Option<&FullName> {
        self.array_names.array_name(element)
    }

    fn builtin_array_catalog_name(&self, element: &FullName) -> Option<FullName> {
        self.array_names
            .array_name(self.type_id_impl(element)?)
            .cloned()
    }

    fn get_array_item_type(&self, type_name: &TypeReference) -> Option<TypeReference> {
        if type_name.is_array() == Some(true) {
            Some(type_name.element_type())
        } else {
            if Dialect::from(&self.metadata) != Dialect::postgres() {
                return None;
            }
            let name = self.builtin_cast_key(type_name)?;
            self.get_type_impl(&FullName::with_schema("pg_catalog", name))?;
            // pg_type.json omits typelem for these PostgreSQL catalog vectors.
            let element = match name {
                "int2vector" => "int2",
                "oidvector" => "oid",
                _ => return None,
            };
            Some(TypeReference::from_master_type_name(element))
        }
    }
}

impl TableInfoRead for BaseContext {
    fn table_dependency_targets(&self, id: TableId) -> Option<Vec<DependencyIdentity>> {
        table_info::table_dependency_targets(self, id)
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

    fn get_table_by_id(&self, _id: TableId) -> Option<(&FullName, &Table)> {
        None
    }

    fn frozen_pending_sqlite_foreign_keys(
        &self,
        _access: FrozenCatalogAccess,
        _name: &FullName,
    ) -> Option<FrozenPendingSqliteForeignKeys<'_>> {
        None
    }

    fn get_table_impl(&self, _key: &FullName) -> Option<&Table> {
        None
    }
}

impl ViewInfoRead for BaseContext {
    #[cfg(test)]
    fn deleted_view(&self, _name: &FullName) -> Option<(&View, &ViewDropCause)> {
        None
    }

    fn get_view_by_id(&self, _id: ViewId) -> Option<(&FullName, &View)> {
        None
    }

    fn get_view_impl(&self, _key: &FullName) -> Option<&View> {
        None
    }
}

impl IndexInfoRead for BaseContext {
    fn indexes_for_table_id(&self, _table: TableId) -> Vec<&Index> {
        Vec::new()
    }

    fn indexes_for_view(&self, _view: ViewId) -> Vec<&Index> {
        Vec::new()
    }

    fn index_name_by_id(&self, _id: IndexId) -> Option<&FullName> {
        None
    }

    fn get_index_by_id(&self, _id: IndexId) -> Option<&Index> {
        None
    }

    fn sqlite_maintenance_index(&self, _name: &FullName) -> Option<FullName> {
        None
    }

    fn index_uses_collation(&self, _collation: &FullName) -> bool {
        false
    }

    fn index_has_custom_method(&self, _name: &FullName) -> bool {
        false
    }

    fn index_is_backing_btree(&self, _name: &FullName) -> bool {
        false
    }

    fn indexes_for_relation(&self, _relation: &FullName) -> Vec<&Index> {
        Vec::new()
    }
    fn get_index_impl(&self, _index_name: &FullName) -> Option<&Index> {
        // Builtin metadata contains no index definitions.
        None
    }
}

impl SequenceInfoRead for BaseContext {
    fn get_sequence_by_id(&self, _id: SequenceId) -> Option<(&FullName, &Sequence)> {
        None
    }

    fn sequences_owned_by_table(&self, _id: TableId) -> Vec<Sequence> {
        Vec::new()
    }

    fn sequences_owned_by(&self, _table: &TableName) -> Vec<Sequence> {
        Vec::new()
    }

    fn get_sequence_impl(&self, _seq_name: &FullName) -> Option<&Sequence> {
        None
    }
}

impl FunctionInfoRead for BaseContext {
    fn lookup_sampling_method(&self, _name: &FullName) -> SamplingMethodLookup {
        SamplingMethodLookup::unavailable()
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

    fn local_routines(&self, visit: &mut dyn FnMut(&FullName, &Function)) {
        for routine in self.functions.routines(&self.types) {
            let name = routine.name();
            for mut definition in routine.split_definitions() {
                if let Some(overload) = definition.overloads().iter().next() {
                    definition.set_builtin_properties(
                        self.functions.is_aggregate(name, overload, &self.types),
                        self.functions.returns_set(name, overload, &self.types),
                    );
                }
                visit(name, &definition);
            }
        }
    }

    fn is_aggregate_impl(&self, name: &FullName) -> bool {
        builtin_aggregate(name)
    }
    fn function_preserves_view_rows(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        self.functions
            .preserves_view_rows(name, overload, &self.types)
    }

    fn function_returns_set(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        self.functions.returns_set(name, overload, &self.types)
    }

    fn get_function_impl(&self, name: &FullName) -> Option<FunctionOverloadCollection> {
        let create_function = self.functions.find_function_by_name(name, &self.types)?;
        let mut overloads = FunctionOverloadCollection::default();
        create_function.append_bound_overloads(create_function.name(), &mut overloads);
        Some(overloads)
    }
}

impl BaseContext {
    fn exact_operator(&self, identity: &OperatorIdentity) -> Option<&Operator> {
        self.get_operator_op(identity.name(), identity.kind())
    }

    fn bind_operator_identity(&self, identity: &OperatorIdentity) -> OperatorIdentity {
        let types = identity.operands();
        let left = types
            .left()
            .cloned()
            .map(|reference| self.types.bind_signature_reference(reference));
        let right = self.types.bind_signature_reference(types.right().clone());
        OperatorIdentity::from_signature(identity.name().clone(), left, right)
    }
}

impl OperatorInfoRead for BaseContext {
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

    fn local_operators(&self, visit: &mut OperatorSignatureVisitor<'_>) {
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
                definition.visit_operands(|left, right| {
                    visit(&name, left, right);
                });
            }
        }
    }

    fn operator_id(&self, identity: &OperatorIdentity) -> Option<OperatorId> {
        self.operator_ids.id(&self.bind_operator_identity(identity))
    }

    fn operator_by_id(&self, id: OperatorId) -> Option<OperatorIdentity> {
        self.operator_ids.signature(id)
    }
    fn operator_is_system_required(&self, identity: &OperatorIdentity) -> bool {
        self.bind_operator_identity(identity)
            .exists_in(|bound| self.exact_operator(bound))
    }

    fn operator_links(&self, identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        self.bind_operator_identity(identity)
            .builtin_settings(|bound| self.exact_operator(bound))
    }

    fn operator_result_is_not_null(&self, name: &OperatorName) -> Option<bool> {
        // The shipped equality/inequality implementations return a boolean for non-null
        // operands. This guarantee does not extend to arbitrary SQL functions.
        if [
            OperatorName::from_parts(Some("pg_catalog"), "="),
            OperatorName::from_parts(Some("pg_catalog"), "<>"),
        ]
        .contains(name)
            && self.get_operator_op(name, OperatorKind::Binary).is_some()
        {
            Some(true)
        } else {
            None
        }
    }

    #[tracing::instrument(skip(self))]
    fn get_operator_op(&self, name: &OperatorName, kind: OperatorKind) -> Option<&Operator> {
        if !name.is_valid() {
            return None;
        }

        match kind {
            OperatorKind::Binary => self.binary_operators.get(&name.to_name_string()),
            OperatorKind::LeftUnary => self.left_unary_operators.get(&name.to_name_string()),
            OperatorKind::RightUnary => self.right_unary_operators.get(&name.to_name_string()),
        }
    }
}

impl SearchPathRead for BaseContext {
    fn search_path_dialect(&self) -> Dialect {
        Dialect::from(BaseParseContext::metadata(self))
    }

    fn get_default_schema(&self) -> Option<SchemaName> {
        self.search_path.first().cloned()
    }

    fn get_search_path(&self) -> &[SchemaName] {
        &self.search_path
    }
}

impl GetSourcePathWithSpanOpt for BaseContext {
    fn get_source_path_with_span(&self) -> Option<&SourcePathWithSpan> {
        None
    }
}

impl crate::context::EventTriggerInfoRead for BaseContext {
    fn event_trigger(&self, _name: &str) -> Option<&EventTrigger> {
        None
    }

    #[cfg(test)]
    fn test_event_triggers(&self, _access: FrozenCatalogAccess) -> Option<&EventTriggerCatalog> {
        None
    }

    fn frozen_event_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&EventTriggerBinding> {
        None
    }

    fn frozen_deleted_event_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, EventTriggerBinding>> {
        None
    }

    fn frozen_event_trigger_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: EventTriggerId,
    ) -> Option<&String> {
        None
    }

    fn event_trigger_id(&self, _name: &str) -> Option<EventTriggerId> {
        None
    }
    fn event_trigger_by_id(&self, _id: EventTriggerId) -> Option<(&str, &EventTrigger)> {
        None
    }
}

impl crate::context::ForeignDataWrapperInfoRead for BaseContext {
    fn foreign_data_wrapper_id(&self, _name: &str) -> Option<ForeignDataWrapperId> {
        None
    }

    fn foreign_data_wrapper_by_id(&self, _id: ForeignDataWrapperId) -> Option<&ForeignDataWrapper> {
        None
    }

    fn foreign_data_wrapper(&self, _name: &str) -> Option<&ForeignDataWrapper> {
        None
    }

    fn frozen_wrapper_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&ForeignDataWrapperBinding> {
        None
    }

    fn frozen_deleted_wrapper_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignDataWrapperBinding>> {
        None
    }

    fn frozen_wrapper_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: ForeignDataWrapperId,
    ) -> Option<&String> {
        None
    }
}
impl crate::context::ForeignTableInfoRead for BaseContext {
    fn foreign_table(&self, _name: &FullName) -> Option<&ForeignTable> {
        None
    }

    fn foreign_table_binding(&self, _id: ForeignTableId) -> Option<ForeignTableBinding<'_>> {
        None
    }
}
impl crate::context::ForeignServerInfoRead for BaseContext {
    fn has_user_mapping(&self, _key: &UserMappingIdentity) -> bool {
        false
    }

    fn foreign_server_by_id(&self, _id: ForeignServerId) -> Option<&ForeignServerBinding> {
        None
    }

    fn foreign_server(&self, _name: &str) -> Option<&ForeignServerBinding> {
        None
    }

    fn frozen_server_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&ForeignServerBinding> {
        None
    }

    fn frozen_deleted_server_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignServerBinding>> {
        None
    }

    fn frozen_server_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: ForeignServerId,
    ) -> Option<&String> {
        None
    }
}

impl crate::context::AccessMethodInfoRead for BaseContext {
    fn access_method(&self, _name: &str) -> Option<&AccessMethod> {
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

    fn access_method_can_exclude(&self, name: &str) -> Option<bool> {
        self.catalog_metadata
            .exclusion_capabilities
            .get(name)
            .copied()
            .flatten()
    }
}
#[cfg(test)]
mod test_access_method_capabilities {
    use crate::{
        context::{AccessMethodInfoRead, FrozenBaseContext, ParseContext},
        test_helpers,
        test_helpers::Masters,
    };

    #[test]
    fn custom_method_shadows_inherited_capability_after_same_name_recreation()
    -> testresult::TestResult {
        let mut base = Masters::new().empty_postgres_base()?;
        base.catalog_metadata
            .exclusion_capabilities
            .insert("method_probe".into(), Some(true));
        let base = FrozenBaseContext::from(base);
        assert_eq!(base.access_method_can_exclude("method_probe"), Some(true));

        let mut snapshot = test_helpers::schema_creation_child(base.clone());
        snapshot.enter_builtin_snapshot();
        let snapshot = test_helpers::apply(
            snapshot,
            "CREATE ACCESS METHOD method_probe TYPE INDEX HANDLER hashhandler;",
        )?
        .freeze();
        assert_eq!(
            snapshot.access_method_can_exclude("method_probe"),
            Some(true)
        );
        assert_eq!(
            test_helpers::schema_creation_child(snapshot).access_method_can_exclude("method_probe"),
            Some(true)
        );

        let mut install = test_helpers::schema_creation_child(base);
        assert_eq!(
            install.access_method_can_exclude("method_probe"),
            Some(true)
        );
        install.enter_extension_script("ext_probe", Some("public"));
        let installed = test_helpers::apply(
            install,
            "CREATE ACCESS METHOD method_probe TYPE INDEX HANDLER hashhandler;",
        )?
        .freeze();
        assert_eq!(installed.access_method_can_exclude("method_probe"), None);
        let removed = test_helpers::apply(
            test_helpers::schema_creation_child(installed.clone()),
            "DROP EXTENSION ext_probe CASCADE;",
        )?;
        assert!(removed.access_method("method_probe").is_none());
        assert_eq!(removed.access_method_can_exclude("method_probe"), None);
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(removed.freeze()),
            "CREATE ACCESS METHOD method_probe TYPE TABLE HANDLER heap_tableam_handler;",
        )?
        .freeze();
        assert_eq!(child.access_method_can_exclude("method_probe"), None);
        assert!(installed.access_method("method_probe").is_some());
        Ok(())
    }
}
impl crate::context::ConversionInfoRead for BaseContext {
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

impl crate::context::TextSearchTemplateInfoRead for BaseContext {
    fn text_search_template(&self, _name: &FullName) -> Option<&TextSearchTemplate> {
        None
    }

    fn text_search_template_by_id(&self, _id: TextSearchTemplateId) -> Option<&TextSearchTemplate> {
        None
    }

    fn deleted_text_search_template(
        &self,
        _name: &FullName,
    ) -> Option<TextSearchTemplateDeletion<'_>> {
        None
    }
}
impl crate::context::TextSearchParserInfoRead for BaseContext {
    fn text_search_parser(&self, _name: &FullName) -> Option<&TextSearchParser> {
        None
    }

    fn text_search_parser_by_id(&self, _id: TextSearchParserId) -> Option<&TextSearchParser> {
        None
    }

    fn deleted_text_search_parser(&self, _name: &FullName) -> Option<TextSearchParserDeletion<'_>> {
        None
    }
}
impl crate::context::TextSearchConfigurationInfoRead for BaseContext {
    fn text_search_configuration_binding(
        &self,
        _id: TextSearchConfigurationId,
    ) -> Option<(&FullName, &TextSearchConfiguration)> {
        None
    }

    fn text_search_configuration(&self, _name: &FullName) -> Option<&TextSearchConfiguration> {
        None
    }

    fn frozen_configuration_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<&TextSearchConfiguration> {
        None
    }

    fn frozen_deleted_configuration_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchConfiguration>> {
        None
    }

    fn frozen_configuration_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: TextSearchConfigurationId,
    ) -> Option<&FullName> {
        None
    }
}
impl crate::context::TextSearchDictionaryInfoRead for BaseContext {
    fn text_search_dictionary_by_id(
        &self,
        _id: TextSearchDictionaryId,
    ) -> Option<&TextSearchDictionary> {
        None
    }

    fn text_search_dictionary(&self, _name: &FullName) -> Option<&TextSearchDictionary> {
        None
    }

    fn frozen_visit_local_text_search_dictionaries(
        &self,
        _access: FrozenCatalogAccess,
        _visit: &mut dyn FnMut(&TextSearchDictionary),
    ) {
    }

    fn frozen_dictionary_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<&TextSearchDictionary> {
        None
    }

    fn frozen_deleted_dictionary_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, TextSearchDictionary>> {
        None
    }

    fn frozen_dictionary_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: TextSearchDictionaryId,
    ) -> Option<&FullName> {
        None
    }
}
impl crate::context::OperatorFamilyInfoRead for BaseContext {
    #[cfg(test)]
    fn test_operator_families(
        &self,
        _access: FrozenCatalogAccess,
    ) -> Option<&OperatorFamilyCatalog> {
        Some(&self.operator_families)
    }

    fn frozen_operator_family_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&OperatorFamilyBinding> {
        self.operator_families.frozen_operator_family_binding(key)
    }

    fn frozen_deleted_operator_family_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorFamilyBinding>> {
        self.operator_families
            .frozen_deleted_operator_family_binding(key)
    }

    fn frozen_operator_family_key(
        &self,
        _access: FrozenCatalogAccess,
        id: OperatorFamilyId,
    ) -> Option<&String> {
        self.operator_families.frozen_operator_family_key(id)
    }

    fn operator_registrations(&self, operator: &OperatorIdentity) -> Vec<OperatorRegistration<'_>> {
        self.registration_index.get(&self.types, operator)
    }

    fn master_operator_class(&self, name: &FullName, method: &str) -> Option<&OperatorClass> {
        self.masters.operator_class(name, method)
    }

    fn operator_class_id(&self, name: &FullName, method: &str) -> Option<OperatorClassId> {
        self.masters.operator_class(name, method)?.id()
    }

    fn operator_class_by_id(&self, id: OperatorClassId) -> Option<&OperatorClass> {
        self.masters.operator_class_by_id(id)
    }

    fn operator_class_defaults(&self, method: &str, input: &TypeReference) -> Vec<&OperatorClass> {
        let nominal = match input {
            TypeReference::Bound(bound) => {
                let Some(name) = self.type_name_impl(bound.id()) else {
                    return Vec::new();
                };
                TypeReference::concrete_type_ref(name, bound.is_array())
            }
            _ => input.clone(),
        };
        self.masters.class_defaults(method, &nominal)
    }

    fn operator_family_classes(&self, key: &OperatorFamilyKey) -> Vec<&OperatorClass> {
        self.masters.classes_in_family(key)
    }

    fn operator_family(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        self.operator_families.get(key)
    }

    fn operator_family_id(&self, key: &OperatorFamilyKey) -> Option<OperatorFamilyId> {
        self.operator_families.id(key)
    }

    fn operator_family_by_id(&self, id: OperatorFamilyId) -> Option<&OperatorFamily> {
        self.operator_families.by_id(id)
    }

    fn operator_class_for_family_type(
        &self,
        key: &OperatorFamilyKey,
        typ: &TypeReference,
    ) -> Option<&OperatorClass> {
        self.masters
            .operator_class_for_family_type(key, typ, |left, right| {
                self.same_catalog_type(left, right)
            })
    }

    fn has_default_operator_class(&self, method: &str, typ: &TypeReference) -> bool {
        !self.operator_class_defaults(method, typ).is_empty()
    }
}

impl crate::context::TriggerInfoRead for BaseContext {
    fn partition_trigger_clones(&self, _identity: &TriggerIdentity) -> Vec<TriggerIdentity> {
        Vec::new()
    }

    fn relation_activation_triggers(
        &self,
        _relation: &FullName,
        _scope: TriggerInventoryScope,
    ) -> Result<Vec<TriggerInventoryMember>, AnalysisError> {
        Ok(Vec::new())
    }

    fn internal_trigger_mode(&self, _identity: &InternalTriggerIdentity) -> ActivationMode {
        ActivationMode::Ordinary
    }

    #[cfg(test)]
    fn test_triggers(&self, _access: FrozenCatalogAccess) -> Option<&TriggerCatalog> {
        None
    }

    fn frozen_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<Option<&TriggerBinding>> {
        None
    }

    fn frozen_deleted_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TriggerBinding>> {
        None
    }

    fn frozen_trigger_key(&self, _access: FrozenCatalogAccess, _id: TriggerId) -> Option<&String> {
        None
    }

    fn trigger(&self, _identity: &TriggerIdentity) -> Option<&Trigger> {
        None
    }
}

impl crate::context::TransformationInfoRead for BaseContext {
    fn transformation(&self, _identity: &TransformIdentity) -> Option<&Transform> {
        None
    }

    #[cfg(test)]
    fn test_transforms(&self, _access: FrozenCatalogAccess) -> Option<&TransformCatalog> {
        None
    }

    fn frozen_transform_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&TransformBinding> {
        None
    }

    fn frozen_deleted_transform_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, TransformBinding>> {
        None
    }

    fn frozen_transform_key(
        &self,
        _access: FrozenCatalogAccess,
        _id: TransformId,
    ) -> Option<&String> {
        None
    }
}

impl crate::context::TablespaceInfoRead for BaseContext {
    fn visit_tablespaces(&self, visit: &mut dyn FnMut(&Tablespace)) {
        self.tablespaces.visit_effective(visit);
    }

    fn tablespace(&self, name: &str) -> Option<&Tablespace> {
        self.tablespaces.get(name)
    }

    fn tablespace_by_id(&self, id: TablespaceId) -> Option<&Tablespace> {
        self.tablespaces.by_id(id)
    }
}

impl crate::context::SchemaInfoRead for BaseContext {
    fn sqlite_database(&self, _name: &str) -> Option<SchemaName> {
        None
    }

    fn visit_schema_keys(&self, _visit: &mut dyn FnMut(&FullName, Option<&str>)) {}

    fn schema_members(&self, _schema: &str) -> Vec<SchemaMember<'_>> {
        // The builtin context has no schema dependency registrations.
        Vec::new()
    }
}

impl crate::context::LanguageInfoRead for BaseContext {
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

impl crate::context::dependency::DependencyInfoRead for BaseContext {
    fn registered_dependents(&self, _target: &DependencyIdentity) -> &[DependencyRegistration] {
        &[]
    }

    fn dependency_targets(&self, _dependent: &DependencyIdentity) -> &[DependencyIdentity] {
        &[]
    }
}

impl BaseParseContext for BaseContext {
    fn metadata(&self) -> &SqlFunMetadata {
        &self.metadata
    }

    fn get_args(&self) -> &SqlFunArgs {
        &self.context_args
    }

    fn get_source_file_path(&self) -> Option<&Path> {
        None // BaseContext contains built-in data item, from Non SQL Source
    }
}

fn deserialize_from_path<P, T>(path: P) -> Result<T, AnalysisError>
where
    P: AsRef<Path>,
    T: DeserializeOwned,
{
    Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
}

impl crate::context::ConflictInfoRead for BaseContext {
    fn collation_id(&self, name: &FullName) -> Option<CollationId> {
        self.collation_definition(name)?.id()
    }
    fn database_collation(&self) -> Option<&DatabaseCollation> {
        self.masters.database()
    }
    fn collation_definition(&self, name: &FullName) -> Option<&Collation> {
        self.masters.qualified_collation(name)
    }
    fn collation_by_id(&self, id: CollationId) -> Option<&Collation> {
        self.masters.collation_by_id(id)
    }
    fn operator_class_definition(&self, name: &FullName, method: &str) -> Option<&OperatorClass> {
        self.masters.operator_class(name, method)
    }
    fn lookup_sqlite_collation(&self, name: &FullName) -> CatalogNameLookup {
        self.masters.sqlite_lookup(name)
    }
    fn lookup_collation(&self, name: &FullName) -> CatalogNameLookup {
        conflict_masters_lookup_collation(self, name)
    }
    fn lookup_operator_class(&self, name: &FullName, access_method: &str) -> CatalogNameLookup {
        conflict_masters_lookup_operator_class(self, name, access_method)
    }
    fn infer_conflict_arbiters(
        &self,
        table: &TableName,
        conflict: &InsertConflict,
    ) -> Result<ConflictArbiterInference, AnalysisError> {
        infer_from_catalog(self, table, conflict)
    }
}

impl crate::context::ViewInsertInfoRead for BaseContext {
    fn view_insert_support(&self, _view: &FullName) -> Option<&ViewInsertSupport> {
        None
    }
}

impl crate::context::ViewUpdateInfoRead for BaseContext {
    fn view_update_support(&self, _view: &FullName) -> Option<&ViewUpdateSupport> {
        None
    }
}

impl crate::context::ViewDeleteInfoRead for BaseContext {
    fn view_delete_support(&self, _view: &FullName) -> ViewDeleteSupport {
        todo!("catalog deletable views, INSTEAD OF DELETE triggers and rules")
    }
}

impl crate::context::ViewMergeInfoRead for BaseContext {
    fn view_merge_support(&self, _view: &FullName) -> ViewMergeSupport {
        todo!("catalog MERGE-eligible views, rules, triggers and action columns")
    }
}

impl crate::context::RoleInfoRead for BaseContext {
    fn registered_role_by_name(&self, _name: &str) -> Option<&Role> {
        None
    }

    fn role_by_name(&self, name: &str) -> Option<&Role> {
        self.configured_roles.role(name)
    }
}
impl crate::context::OwnershipInfoRead for BaseContext {
    fn large_object_privilege_declarations(&self, _oid: u32) -> &[ObjectPrivilegeDeclaration] {
        &[]
    }

    fn schema_comment(&self, _name: &str) -> Option<&str> {
        None
    }

    fn frozen_exact_ownership(
        &self,
        _access: FrozenCatalogAccess,
        _identity: &OwnershipIdentity,
    ) -> Option<&OwnedObjectDefinition> {
        None
    }

    fn routine_identity_by_id(&self, id: RoutineId) -> Option<OwnershipIdentity> {
        self.functions.routine_identity_by_id(id, &self.types)
    }

    fn schema_definition(&self, name: &str) -> Option<&Schema> {
        self.bootstrap_schemas.get(name)
    }

    fn schema_is_system_required(&self, name: &str) -> bool {
        // pg_namespace.dat bootstrap OIDs 11 and 99. initdb also ships unpinned schemas.
        self.bootstrap_schemas.contains_key(name) && matches!(name, "pg_catalog" | "pg_toast")
    }

    fn routine_definitions(&self, name: &FullName) -> Vec<Function> {
        if name
            .schema()
            .is_some_and(|schema| schema.canonical().as_str() != "pg_catalog")
        {
            return Vec::new();
        }
        let Some(function) = self.functions.find_function_by_name(name, &self.types) else {
            return Vec::new();
        };
        let mut definitions = function.split_definitions();
        for definition in &mut definitions {
            if let Some(overload) = definition.overloads().get_at(0) {
                definition.set_builtin_properties(
                    self.functions.is_aggregate(name, overload, &self.types),
                    self.functions.returns_set(name, overload, &self.types),
                );
            }
        }
        definitions
    }
    fn ownership_definitions(
        &self,
        kind: ObjectKind,
        name: &FullName,
    ) -> Vec<OwnedObjectDefinition> {
        model_definitions(self, kind, name)
    }
}

impl crate::context::ObjectInfoRead for BaseContext {
    fn resolve_relation_name(&self, name: &FullName) -> Option<FullName> {
        object_info::resolve_relation_name(self, name)
    }

    #[cfg(not(test))]
    fn local_named_objects(&self, visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        for name in self.bootstrap_schemas.keys() {
            visit(NamedCatalogKind::Schema, &FullName::from_local_name(name));
        }
        self.masters.visit_collation_names(&mut |name| {
            visit(NamedCatalogKind::Collation, name);
        });
        for class in self.masters.operator_classes() {
            visit(
                NamedCatalogKind::OperatorClass(class.access_method()),
                &class.qualified_name(),
            );
        }
        self.operator_families
            .visit_local(|key| visit(NamedCatalogKind::OperatorFamily(key.method()), key.name()));
        self.types.visit_listed_types(visit);
    }

    #[cfg(test)]
    fn local_named_objects(&self, _visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        panic!("This API is for external use only");
    }

    fn sqlite_relation_identity(&self, _name: &FullName) -> Option<FullName> {
        None
    }

    fn object_kind(&self, _: &FullName) -> Option<Kind> {
        None
    }
}
impl crate::context::ExtensionInfoRead for BaseContext {
    fn extension_schema(&self, _name: &str) -> Option<&str> {
        None
    }

    fn extension_definition(&self, _name: &str) -> Option<ExtensionDefinition<'_>> {
        None
    }

    fn extension_membership_history(
        &self,
        _member: &OwnershipIdentity,
    ) -> &[ExtensionMembershipChange] {
        &[]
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
}
impl crate::context::RuleInfoRead for BaseContext {
    fn rule(&self, _identity: &RuleIdentity) -> Option<&Rule> {
        None
    }

    #[cfg(test)]
    fn test_rules(&self, _access: FrozenCatalogAccess) -> Option<&RuleCatalog> {
        None
    }

    fn frozen_rule_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<Option<&RuleBinding>> {
        None
    }

    fn frozen_deleted_rule_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, RuleBinding>> {
        None
    }

    fn frozen_rule_key(&self, _access: FrozenCatalogAccess, _id: RuleId) -> Option<&String> {
        None
    }
}

impl crate::context::CollationInfoRead for BaseContext {
    fn sqlite_registered_collation(&self, _name: &FullName) -> Option<FullName> {
        None
    }

    fn turso_locale_collation(&self, _name: &FullName) -> Option<FullName> {
        None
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

impl crate::context::OperatorClassInfoRead for BaseContext {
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

impl crate::context::UserMappingInfoRead for BaseContext {
    #[cfg(test)]
    fn test_mappings(&self, _access: FrozenCatalogAccess) -> Option<&MappingCatalog> {
        None
    }

    fn frozen_user_mapping_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<&UserMapping> {
        None
    }

    fn frozen_deleted_user_mapping_binding(
        &self,
        _access: FrozenCatalogAccess,
        _key: &String,
    ) -> Option<DeletedCatalogBinding<'_, UserMapping>> {
        None
    }

    fn frozen_user_mapping_key(&self, _access: FrozenCatalogAccess, _id: u64) -> Option<&String> {
        None
    }
}

impl crate::context::LargeObjectInfoRead for BaseContext {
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
