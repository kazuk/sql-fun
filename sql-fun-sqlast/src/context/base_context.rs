#[cfg(not(test))]
use crate::context::NamedCatalogKind;
#[cfg(not(test))]
use crate::context::NamedQuery;
#[cfg(not(test))]
use crate::context::NamedSummary;
use crate::context::SchemaEntry;
use crate::context::SchemaId;
#[cfg(not(test))]
use crate::context::base_parse_context::Listing;
use crate::context::schema_file_context::layered_map::LayeredCatalogMap;
use crate::context::{FrozenCatalog, type_info::TypeEntry};
use crate::sem::OwnershipIdentity;
mod aggregate_info;
mod builtin_casts;
mod builtin_fun;
mod builtin_ope;

pub use self::{
    builtin_casts::PgBuiltinCasts, builtin_fun::PgBuiltInFunctions, builtin_ope::PgBuiltinOperators,
};
use crate::sem::pg_type::{PhysicalTypeLayout, TypeStorage};
use crate::{
    TrieMap,
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, ConflictMasters, FunctionInfoRead, GetSourcePathWithSpanOpt,
        IndexInfoRead, OperatorInfoRead, OperatorSignatureVisitor, SearchPathRead,
        SequenceInfoRead, TableInfoRead, TypeId, TypeInfoRead, ViewInfoRead,
        base_context::aggregate_info::builtin_aggregate,
        ownership::ConfiguredRoles,
        type_info::{GeneratedArrayNames, TypeMap},
    },
    names::{FullName, OperatorName, SchemaName, TableName},
    sem::{
        AnalysisError, CastDefinition, CatalogNameLookup, CollationDefinition,
        ConflictArbiterInference, CreateFunction, CreateIndex, CreateSchema, CreateSequence,
        CreateTable, CreateTrigger, DatabaseCollation, FunctionOverloadCollection, InsertConflict,
        Kind, OperatorClassDefinition, OperatorDefinition, OperatorFamily, OperatorFamilyKey,
        OperatorIdentity, OperatorLinks, OverloadVariant, OwnedObjectDefinition, Role,
        SourcePathWithSpan, TriggerIdentity, TypeCategory as SemTypeCategory, TypeDefinition,
        TypeReference, ViewDeleteSupport, ViewInsertSupport, ViewLike, ViewMergeSupport,
        ViewUpdateSupport,
        conflict_info::infer_from_catalog,
        conflict_masters::{
            lookup_collation as conflict_masters_lookup_collation,
            lookup_operator_class as conflict_masters_lookup_operator_class,
        },
        operator_family::seed as operator_family_seed,
        ownership::model_definitions,
    },
};
use ::sql_fun_core::{PostgresBuiltinPaths, SqlFunArgs, SqlFunMetadata};
use serde::de::DeserializeOwned;
use std::{fs::File, io::BufReader, path::Path};

/// Builtin schema information initialized from the selected metadata.
#[derive(Debug)]
pub struct BaseContext {
    bootstrap_schemas: BootstrapSchemas,
    configured_roles: ConfiguredRoles,
    context_args: SqlFunArgs,
    metadata: SqlFunMetadata,
    types: TypeMap,
    array_names: GeneratedArrayNames,
    binary_ordered_types: std::collections::HashSet<FullName>,
    casts: std::collections::HashMap<
        TypeReference,
        std::collections::HashMap<TypeReference, CastDefinition>,
    >,
    binary_operators: TrieMap<OperatorDefinition>,
    left_unary_operators: TrieMap<OperatorDefinition>,
    right_unary_operators: TrieMap<OperatorDefinition>,
    search_path: Vec<SchemaName>,
    functions: PgBuiltInFunctions,
    masters: ConflictMasters,
    operator_families: std::collections::HashMap<OperatorFamilyKey, OperatorFamily>,
    catalog_metadata: CatalogMetadata,
}

#[derive(Debug, Default, serde::Deserialize)]
struct CatalogMetadata {
    #[serde(default)]
    scope: serde_json::Value,
    #[serde(default)]
    exclusion_capabilities: std::collections::HashMap<String, Option<bool>>,
}

impl CatalogMetadata {
    fn bootstrap_schemas(&self, dialect: Dialect) -> BootstrapSchemas {
        BootstrapSchemas::new(
            dialect,
            self.scope.as_str() == Some("bootstrap-pg_catalog-and-information_schema"),
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BootstrapSchemas(LayeredCatalogMap<String, SchemaEntry>);

impl BootstrapSchemas {
    pub(crate) fn new(dialect: Dialect, information_schema: bool) -> Self {
        if dialect != Dialect::postgres() {
            return Self(LayeredCatalogMap::default());
        }
        let names: &[&str] = if information_schema {
            &["pg_catalog", "pg_toast", "public", "information_schema"]
        } else {
            &["pg_catalog", "pg_toast", "public"]
        };
        let mut schemas = LayeredCatalogMap::default();
        for &name in names {
            schemas.insert(
                &name.to_owned(),
                SchemaEntry::new(CreateSchema::new(name, &[])),
            );
        }
        Self(schemas)
    }
    pub(crate) fn get(&self, name: &str) -> Option<&SchemaEntry> {
        self.0.get(&name.to_owned())
    }
    pub(crate) fn key(&self, id: SchemaId) -> Option<&String> {
        Some(self.0.by_id(id)?.0)
    }
}

#[cfg(test)]
mod test_catalog_metadata {
    use crate::{ast::Dialect, context::base_context::CatalogMetadata};

    #[rstest::rstest]
    #[case::missing("{}")]
    #[case::unknown(r#"{"scope":"custom"}"#)]
    fn keeps_default_schemas_without_builtin_scope(#[case] json: &str) {
        let metadata: CatalogMetadata = serde_json::from_str(json).unwrap();
        let schemas = metadata.bootstrap_schemas(Dialect::postgres());
        assert!(schemas.get("public").is_some());
        assert!(schemas.get("pg_catalog").is_some());
        assert!(schemas.get("pg_toast").is_some());
        assert!(schemas.get("information_schema").is_none());
    }
}

#[derive(serde::Deserialize)]
struct BuiltinTypeInfo {
    schema: String,
    name: String,
    #[serde(default)]
    category: Option<SemTypeCategory>,
    #[serde(deserialize_with = "crate::sem::pg_type::deserialize_collatable")]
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
    definitions: TrieMap<TypeDefinition>,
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
        context::{BaseParseContext, base_context::BuiltinTypeInfo},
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
                    TypeReference::dynamic(loaded).collation_capability(&context),
                    record.collatable,
                );
                let json = serde_json::to_string(loaded).unwrap();
                let restored: TypeDefinition = serde_json::from_str(&json).unwrap();
                assert_eq!(restored, *loaded);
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
                types.store_definition(name, definition.clone(), None);
            }
        }
        let search_path = Self::setup_search_path(context_args, metadata)?;
        let functions = PgBuiltInFunctions::load_from(builtin_functions, function_details)?;
        let binary_operators = PgBuiltinOperators::load_binary(paths.binary_operators()?, &types)?;
        let left_unary_operators =
            PgBuiltinOperators::load_left_unary(paths.left_unary_operators()?, &types)?;
        let right_unary_operators =
            PgBuiltinOperators::load_right_unary(paths.right_unary_operators()?, &types)?;
        let masters = if Dialect::from(metadata) == Dialect::sqlite() {
            ConflictMasters::sqlite()
        } else {
            ConflictMasters::load(&paths.collations()?, &paths.operator_classes()?)?
        };

        let operator_families = if Dialect::from(metadata) == Dialect::sqlite() {
            Default::default()
        } else {
            operator_family_seed::load(&paths.operator_families()?, |reference| {
                types.bind_signature_reference(reference)
            })?
        };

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
            configured_roles: metadata.into(),
            context_args: context_args.clone(),
            metadata: metadata.clone(),
            functions,
            masters,
            operator_families,
            catalog_metadata,
            types,
            array_names,
            binary_ordered_types,
            casts,
            binary_operators,
            left_unary_operators,
            right_unary_operators,
            search_path,
        })
    }
}

#[cfg(test)]
mod test_required_masters {

    use crate::{ast::Dialect, test_helpers::conflict_masters as test_helpers};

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
            let type_definition = TypeDefinition::from(&builtin_type);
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
        context::base_context::BaseContext,
        names::FullName,
        sem::TypeReference,
        test_helpers::{TestParseContext, type_catalog as test_helpers},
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
            assert!(loaded.creation_location(&context).is_none());
            assert_eq!(
                TypeReference::dynamic(loaded).collation_capability(&context),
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

#[cfg(test)]
mod test_metadata;

impl FrozenCatalog for BaseContext {
    fn type_entry(&self, name: &FullName) -> Option<&TypeEntry> {
        self.types.get(name)
    }
}

impl TypeInfoRead for BaseContext {
    fn type_id_impl(&self, name: &FullName) -> Option<TypeId> {
        self.types.effective_id(name)
    }

    fn type_declaration_impl(&self, id: TypeId) -> Option<(&FullName, &TypeDefinition)> {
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
    fn get_type_impl(&self, key: &FullName) -> Option<&TypeDefinition> {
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
    fn get_table_impl(&self, _key: &FullName) -> Option<&CreateTable> {
        None
    }
}

impl ViewInfoRead for BaseContext {
    fn get_view_impl(&self, _key: &FullName) -> Option<&ViewLike> {
        None
    }
}

impl IndexInfoRead for BaseContext {
    fn indexes_for_relation(&self, _relation: &FullName) -> Vec<&CreateIndex> {
        Vec::new()
    }
    fn get_index_impl(&self, _index_name: &FullName) -> Option<&CreateIndex> {
        // Builtin metadata contains no index definitions.
        None
    }
}

impl SequenceInfoRead for BaseContext {
    fn get_sequence_impl(&self, _seq_name: &FullName) -> Option<&CreateSequence> {
        None
    }
}

impl FunctionInfoRead for BaseContext {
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
    fn operator_is_system_required(&self, identity: &OperatorIdentity) -> bool {
        self.bind_operator_identity(identity).exists_in(self)
    }

    fn operator_links(&self, identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        self.bind_operator_identity(identity).builtin_settings(self)
    }

    fn operator_result_is_not_null(&self, name: &OperatorName) -> Option<bool> {
        // The shipped equality/inequality implementations return a boolean for non-null
        // operands. This guarantee does not extend to arbitrary SQL functions.
        if [
            OperatorName::from_parts(Some("pg_catalog"), "="),
            OperatorName::from_parts(Some("pg_catalog"), "<>"),
        ]
        .contains(name)
            && self.get_operator_op(name, true, true).is_some()
        {
            Some(true)
        } else {
            None
        }
    }

    #[tracing::instrument(skip(self))]
    fn get_operator_op(
        &self,
        name: &OperatorName,
        has_left: bool,
        has_right: bool,
    ) -> Option<&OperatorDefinition> {
        if !name.is_valid() {
            return None;
        }

        match (has_left, has_right) {
            (true, true) => self.binary_operators.get(&name.to_name_string()),
            (true, false) => self.left_unary_operators.get(&name.to_name_string()),
            (false, true) => self.right_unary_operators.get(&name.to_name_string()),
            _ => panic!("no-param operator lookup"),
        }
    }
}

impl SearchPathRead for BaseContext {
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

impl crate::context::EventTriggerInfoRead for BaseContext {}

impl crate::context::ForeignDataWrapperInfoRead for BaseContext {}
impl crate::context::ForeignTableInfoRead for BaseContext {}
impl crate::context::ForeignServerInfoRead for BaseContext {}

impl crate::context::AccessMethodInfoRead for BaseContext {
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
        test_helpers::{conflict_masters::Masters, schema_creation},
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

        let mut install = schema_creation::child(base);
        install.enter_extension_script("ext_probe", Some("public"));
        let installed = schema_creation::apply(
            install,
            "CREATE ACCESS METHOD method_probe TYPE INDEX HANDLER hashhandler;",
        )?
        .freeze();
        assert_eq!(installed.access_method_can_exclude("method_probe"), None);
        let child = schema_creation::apply(
            schema_creation::child(installed.clone()),
            "DROP EXTENSION ext_probe CASCADE;
             CREATE ACCESS METHOD method_probe TYPE TABLE HANDLER heap_tableam_handler;",
        )?
        .freeze();
        assert_eq!(child.access_method_can_exclude("method_probe"), None);
        assert!(installed.access_method("method_probe").is_some());
        Ok(())
    }
}
impl crate::context::ConversionInfoRead for BaseContext {}

impl crate::context::TextSearchTemplateInfoRead for BaseContext {}
impl crate::context::TextSearchParserInfoRead for BaseContext {}
impl crate::context::TextSearchConfigurationInfoRead for BaseContext {}
impl crate::context::TextSearchDictionaryInfoRead for BaseContext {}
impl crate::context::OperatorFamilyInfoRead for BaseContext {
    fn operator_families(&self) -> Vec<&OperatorFamily> {
        self.operator_families.values().collect()
    }

    fn operator_classes(&self) -> Vec<&OperatorClassDefinition> {
        self.masters.operator_classes().iter().collect()
    }

    fn operator_family(&self, key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        self.operator_families.get(key)
    }

    fn operator_class_for_family_type(
        &self,
        key: &OperatorFamilyKey,
        typ: &TypeReference,
    ) -> Option<&OperatorClassDefinition> {
        self.masters
            .operator_class_for_family_type(key, typ, |left, right| {
                self.same_catalog_type(left, right)
            })
    }

    fn has_default_operator_class(&self, method: &str, typ: &TypeReference) -> bool {
        self.masters
            .has_default_operator_class(method, typ, |left, right| {
                self.same_catalog_type(left, right)
            })
    }
}

impl crate::context::TriggerInfoRead for BaseContext {
    fn trigger(&self, _identity: &TriggerIdentity) -> Option<&CreateTrigger> {
        None
    }
}

impl crate::context::TransformationInfoRead for BaseContext {}

impl BaseParseContext for BaseContext {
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

    fn local_routines(&self, visit: &mut dyn FnMut(&FullName, &CreateFunction)) {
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

    #[cfg(not(test))]
    fn named_summaries(&self, query: &NamedQuery<'_>) -> Vec<NamedSummary<'_>> {
        let mut listing = Listing::new(query);
        self.bootstrap_schemas
            .0
            .list_unqualified(NamedCatalogKind::Schema, &mut listing);
        for class in self.masters.operator_classes() {
            listing.include(
                NamedCatalogKind::OperatorClass(class.access_method()),
                &class.qualified_name(),
            );
        }
        for key in self.operator_families.keys() {
            listing.include(NamedCatalogKind::OperatorFamily(key.method()), key.name());
        }
        self.types.list_types(&mut listing);
        listing.finish()
    }

    fn sqlite_relation_identity(&self, _name: &FullName) -> Option<FullName> {
        None
    }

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
    fn database_collation(&self) -> Option<&DatabaseCollation> {
        self.masters.database()
    }
    fn collation_definition(&self, name: &FullName) -> Option<&CollationDefinition> {
        self.masters.qualified_collation(name)
    }
    fn operator_class_definition(
        &self,
        name: &FullName,
        method: &str,
    ) -> Option<&OperatorClassDefinition> {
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
    fn schema_entry(&self, name: &str) -> Option<&SchemaEntry> {
        self.bootstrap_schemas.get(name)
    }
    fn schema_key(&self, id: SchemaId) -> Option<&String> {
        self.bootstrap_schemas.key(id)
    }
    fn schema_is_system_required(&self, name: &str) -> bool {
        // pg_namespace.dat bootstrap OIDs 11 and 99. initdb also ships unpinned schemas.
        self.bootstrap_schemas.get(name).is_some() && matches!(name, "pg_catalog" | "pg_toast")
    }

    fn schema_routine_targets(&self, schema: &str) -> Vec<OwnershipIdentity> {
        let mut targets = Vec::new();
        if schema == "pg_catalog" {
            self.local_routines(&mut |name, definition| {
                targets.push(definition.ownership_identity(name))
            });
        }
        targets
    }
    fn routine_definitions(&self, name: &FullName) -> Vec<CreateFunction> {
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
    fn object_kind(&self, _: &FullName) -> Option<Kind> {
        None
    }
}
impl crate::context::ExtensionInfoRead for BaseContext {
    fn extension_exists(&self, _: &str) -> bool {
        false
    }
}
impl crate::context::RuleInfoRead for BaseContext {}
