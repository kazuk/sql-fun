use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::Type,
    context::{
        BaseParseContext, EventTriggerCatalog, ExtensionInfoRead, FrozenCatalog,
        GetSourcePathWithSpanOpt, LargeObjectCatalog, MappingCatalog, RuleCatalog, ServerCatalog,
        TransformCatalog, TriggerCatalog, TypeId, TypeInfoRead, TypeInfoWrite, WrapperCatalog,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRemovalSource,
        },
        schema_file_context::{
            DictionaryCatalog, PendingSqliteForeignKeys, SchemaCatalog, SchemaFileContext,
            dependency::DependentNamedType,
            layered_map::{
                AccessMethodCatalog, CollationCatalog, ConfigurationCatalog, ConversionCatalog,
                ExtensionCatalog, LanguageCatalog, OperatorCatalog, OperatorClassCatalog,
                OperatorFamilyCatalog, routine_catalog::RoutineCatalog,
            },
            table_rename::RenameUpdates,
        },
    },
    error::AnalysisError,
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        CreateCompositeType, CreateDomain, CreateEnum, DropType, ExtensionMembershipChange, Kind,
        OwnedObjectDefinition, OwnershipIdentity, RemovalCause, SourcePathWithSpan, TableId,
        TypeDefinition, TypeReference,
    },
};

#[derive(Debug)]
pub(super) struct CompositeAttribute(TypeId, ColumnName);

impl CompositeAttribute {
    pub(super) const fn new(relation: TypeId, name: ColumnName) -> Self {
        Self(relation, name)
    }
}

impl CatalogDependent for CompositeAttribute {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_composite_relation(self.0) {
            return Ok(());
        }
        let catalog = &mut context.inner.catalog;
        if let Some((name, entry)) = catalog.type_declaration_impl(self.0)
            && let Some(definition) = entry.without_attribute(&self.1)
        {
            let name = name.clone();
            catalog.store_type_definition(&name, definition);
        } else {
            return AnalysisError::raise_unexpected_input("dependent composite type is missing");
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(in crate::context) struct TypeDeletion {
    cause: RemovalCause,
    source: Option<SourcePathWithSpan>,
}
impl std::fmt::Debug for TypeDeletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypeDeletion")
            .field("cause", &self.cause)
            .field("source", &self.source)
            .finish()
    }
}
impl From<DependencyRemovalSource<'_>> for TypeDeletion {
    fn from(source: DependencyRemovalSource<'_>) -> Self {
        Self {
            cause: source.removal_cause(),
            source: source.source_span().cloned(),
        }
    }
}

impl SchemaCatalog {
    pub(super) fn type_name_is_masked(&self, name: &FullName) -> bool {
        self.types.masks_type(name)
    }

    pub(super) fn remove_named_type(&mut self, id: TypeId, source: DependencyRemovalSource<'_>) {
        let Some((name, definition)) = self.type_declaration_impl(id) else {
            return;
        };
        let name = name.clone();
        let kind = if definition.is_domain() {
            ObjectKind::DOMAIN
        } else {
            ObjectKind::TYPE
        };
        let member = OwnershipIdentity::named(kind, &name);
        if let Some(extension) = self.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, self.source.as_ref());
            self.apply_extension_membership(&change);
        }
        let identity = DependencyIdentity::Type(TypeReference::bound(id, false));
        self.clear_dependencies(&identity);
        self.types.remove_by_id(id, source.into());
    }
    pub(super) fn drop_type_entry(&mut self, name: &FullName, source: DependencyRemovalSource<'_>) {
        self.types.remove(name, source.into());
    }
}
#[cfg(test)]
mod test_type_deletion {
    use crate::{
        context::{
            ParseContext, TypeInfoRead, schema_file_context::layered_map::IdentifiedDefinition,
        },
        names::FullName,
        sem::RemovalCause,
        test_helpers::{
            apply, apply_located_ownership_sql, postgres, schema_creation_child as child,
        },
    };
    use std::path::Path;

    #[rstest::rstest]
    #[case::direct(
        "CREATE TYPE public.original AS ENUM ('ok'); ALTER TYPE public.original RENAME TO item;",
        "DROP TYPE public.item",
        true
    )]
    #[case::row(
        "CREATE TABLE public.item(i integer);",
        "DROP TABLE public.item",
        false
    )]
    fn retains_source_and_retires_identity(
        #[case] setup: &str,
        #[case] statement: &str,
        #[case] direct: bool,
    ) -> testresult::TestResult {
        let parent = postgres(setup)?.freeze();
        let name = FullName::with_schema("public", "item");
        let id = parent.type_id_impl(&name).unwrap();
        let array = parent.generated_array_name_impl(id).unwrap();
        let dropped = apply_located_ownership_sql(
            child(parent.clone()),
            &format!("-- drop\n{statement};"),
            statement,
        )?;
        let (entry, deletion) = dropped.inner.catalog.types.deleted(&name).unwrap();
        assert_eq!(entry.identity(), id);
        if direct {
            assert_eq!(entry.applied_alter_locations().len(), 1);
            assert!(entry.creation_location(|_| None).is_some());
        }
        assert!(matches!(
            (&deletion.cause, direct),
            (RemovalCause::Type, true) | (RemovalCause::Table(_), false)
        ));
        let location = deletion.source.as_ref().unwrap();
        assert_eq!(location.source_path(), Path::new("creation.sql"));
        assert_eq!(location.span().offset(), "-- drop\n".len());
        assert_eq!(location.span().len(), statement.len());
        assert!(dropped.type_name_impl(id).is_none());
        assert!(dropped.array_type_by_catalog_name(array).is_none());
        let recreated = apply(dropped, "CREATE TYPE public.item AS ENUM ('new');")?;
        assert_ne!(recreated.type_id_impl(&name).unwrap(), id);
        assert!(recreated.type_definition_impl(id).is_none());
        assert_eq!(parent.type_id_impl(&name), Some(id));
        Ok(())
    }
}
impl SchemaCatalog {
    pub(super) fn register_type_namespace(&mut self, name: &FullName) {
        if let Some(id) = self.type_id_impl(name) {
            self.register_namespace(
                name,
                DependentNamedType::registration(id, DependencyKind::Normal),
            );
        }
    }

    fn move_type_namespace(
        &mut self,
        old: &FullName,
        new: &FullName,
        id: TypeId,
        array_destination: Option<&FullName>,
    ) {
        if let Some(schema) = old.schema() {
            let source = DependencyIdentity::Schema(schema.as_str().to_owned());
            self.unregister_dependency(
                &source,
                &DependencyIdentity::Type(TypeReference::bound(id, false)),
            );
            if let Some(array_name) = array_destination {
                let array = DependencyIdentity::Type(TypeReference::bound(id, true));
                let registration = self
                    .registered_dependents(&source)
                    .iter()
                    .find(|edge| edge.dependent() == &array)
                    .cloned();
                if let Some(registration) = registration {
                    self.unregister_dependency(&source, &array);
                    self.register_namespace(array_name, registration);
                }
            }
        }
        self.register_type_namespace(new);
        if let Some(array_name) = array_destination {
            self.generated_arrays.insert(id, array_name.clone());
        }
    }

    pub(super) fn store_type_definition(&mut self, name: &FullName, definition: Type) {
        self.types.store_definition(name, definition);
    }

    pub(super) fn ensure_generated_array(&mut self, element: &FullName) {
        if Dialect::from(self.metadata()) != Dialect::postgres() {
            return;
        }
        if let Some(id) = self.type_id_impl(element)
            && self.generated_array_name_impl(id).is_none()
        {
            self.assign_generated_array(id, element, false);
        }
    }

    pub(super) fn rename_generated_array(&mut self, element: &FullName) {
        if let Some(id) = self.type_id_impl(element)
            && self
                .type_definition_impl(id)
                .is_some_and(|ty| ty.has_postgres_array_type())
        {
            self.assign_generated_array(id, element, false);
        }
    }

    pub(super) fn vacate_generated_array_name(&mut self, name: &FullName) {
        if let Some(TypeReference::Bound(bound)) = self.array_type_by_catalog_name(name) {
            self.assign_generated_array(bound.id(), name, true);
        }
    }

    fn assign_generated_array(&mut self, id: TypeId, stem: &FullName, displacement: bool) {
        let use_suffix = !displacement && self.postgres_version().is_some_and(|v| v.major() >= 16);
        let stem_text = stem.name().as_str();
        for attempt in 0.. {
            let prefix = if use_suffix {
                "_".to_owned()
            } else {
                "_".repeat(attempt + 1)
            };
            let suffix = if use_suffix && attempt != 0 {
                format!("_{attempt}")
            } else {
                String::new()
            };
            let capacity = 63usize
                .checked_sub(prefix.len() + suffix.len())
                .expect("array name space exhausted");
            let mut end = stem_text.len().min(capacity);
            while !stem_text.is_char_boundary(end) {
                end -= 1;
            }
            let local = LocalName::from(format!("{prefix}{}{suffix}", &stem_text[..end]).as_str());
            let candidate =
                FullName::new(&stem.catalog().cloned(), &stem.schema().cloned(), &local);
            if self.get_type_impl(&candidate).is_some()
                || self.array_type_by_catalog_name(&candidate).is_some()
            {
                continue;
            }
            self.generated_arrays.insert(id, candidate);
            break;
        }
    }
}

impl FrozenCatalog for SchemaCatalog {
    fn pending_sqlite_foreign_keys(&self, name: &FullName) -> Option<&PendingSqliteForeignKeys> {
        self.tables.pending_sqlite_foreign_keys(name)
    }

    fn operators(&self) -> Option<&OperatorCatalog> {
        Some(&self.operators)
    }
    fn operator_class_catalog(&self) -> Option<&OperatorClassCatalog> {
        Some(&self.operator_classes)
    }
    fn operator_families(&self) -> Option<&OperatorFamilyCatalog> {
        Some(&self.operator_families)
    }
    fn exact_ownership(&self, identity: &OwnershipIdentity) -> Option<&OwnedObjectDefinition> {
        if self.ownership.is_removed(identity) {
            return None;
        }
        if let Some(definition) = self.ownership.get(identity) {
            Some(definition)
        } else {
            self.base.exact_ownership(identity)
        }
    }
    fn wrappers(&self) -> Option<&WrapperCatalog> {
        Some(&self.foreign_data_wrappers)
    }
    fn mappings(&self) -> Option<&MappingCatalog> {
        Some(&self.user_mappings)
    }
    fn event_triggers(&self) -> Option<&EventTriggerCatalog> {
        Some(&self.event_triggers)
    }
    fn large_objects(&self) -> Option<&LargeObjectCatalog> {
        Some(&self.large_objects)
    }
    fn rules(&self) -> Option<&RuleCatalog> {
        Some(&self.rules)
    }
    fn collations(&self) -> Option<&CollationCatalog> {
        Some(&self.collations)
    }
    fn transforms(&self) -> Option<&TransformCatalog> {
        Some(&self.transforms)
    }
    fn triggers(&self) -> Option<&TriggerCatalog> {
        Some(&self.triggers)
    }
    fn languages(&self) -> Option<&LanguageCatalog> {
        Some(&self.languages)
    }
    fn extensions(&self) -> Option<&ExtensionCatalog> {
        Some(&self.extensions)
    }
    fn configurations(&self) -> Option<&ConfigurationCatalog> {
        Some(&self.text_search_configurations)
    }

    fn access_methods(&self) -> Option<&AccessMethodCatalog> {
        Some(&self.access_methods)
    }

    fn conversions(&self) -> Option<&ConversionCatalog> {
        Some(&self.conversions)
    }

    fn dictionaries(&self) -> Option<&DictionaryCatalog> {
        Some(&self.text_search_dictionaries)
    }
    fn servers(&self) -> Option<&ServerCatalog> {
        Some(&self.foreign_servers)
    }
    fn routines(&self) -> Option<&RoutineCatalog> {
        Some(&self.functions)
    }
    fn type_entry(&self, name: &FullName) -> Option<&Type> {
        self.types.get(name)
    }
}

impl TypeInfoRead for SchemaCatalog {
    fn type_id_impl(&self, name: &FullName) -> Option<TypeId> {
        self.types.effective_id(name)
    }
    fn type_declaration_impl(&self, id: TypeId) -> Option<(&FullName, &Type)> {
        self.types.declaration(id)
    }
    fn local_type_references(&self) -> Vec<TypeReference> {
        self.types.cast_candidates().collect()
    }
    fn type_references(&self) -> Vec<TypeReference> {
        let mut types = self.base.type_references();
        types.extend(
            self.types
                .cast_candidates()
                .flat_map(|source| [source.clone(), source.array_type()]),
        );
        types.retain(|ty| {
            ty.type_definition().is_some()
                || ty
                    .full_name()
                    .is_none_or(|name| !self.types.masks_type(name))
        });
        types.sort_by_cached_key(|ty| format!("{ty:?}"));
        types.dedup();
        types
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.base.builtin_type_ordered(name)
    }

    fn get_type_impl(&self, key: &FullName) -> Option<&Type> {
        self.types.definition_named(key)
    }

    fn generated_array_name_impl(&self, element: TypeId) -> Option<&FullName> {
        self.type_name_impl(element)?;
        match self.generated_arrays.array_name(element) {
            Some(name) => Some(name),
            None => self.base.generated_array_name_impl(element),
        }
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        if Dialect::from(self.metadata()) != Dialect::postgres()
            || self.get_type_impl(key).is_some()
        {
            return None;
        }
        if let Some(id) = self.generated_arrays.element_id(key)
            && self.generated_array_name_impl(id) == Some(key)
        {
            return Some(TypeReference::bound(id, true));
        }
        let inherited = self.base.array_type_by_catalog_name(key)?;
        if let TypeReference::Bound(bound) = inherited
            && self.generated_array_name_impl(bound.id()) != Some(key)
        {
            return None;
        }
        Some(inherited)
    }

    fn builtin_array_catalog_name(&self, element: &FullName) -> Option<FullName> {
        self.base.builtin_array_catalog_name(element)
    }

    fn get_array_item_type(&self, type_name: &TypeReference) -> Option<TypeReference> {
        if type_name.is_array() == Some(true) {
            Some(type_name.element_type())
        } else {
            self.base.get_array_item_type(type_name)
        }
    }
}

impl TypeInfoRead for SchemaFileContext {
    fn type_id_impl(&self, name: &FullName) -> Option<TypeId> {
        self.inner.catalog.type_id_impl(name)
    }

    fn type_declaration_impl(&self, id: TypeId) -> Option<(&FullName, &Type)> {
        self.inner.catalog.type_declaration_impl(id)
    }

    fn generated_array_name_impl(&self, element: TypeId) -> Option<&FullName> {
        self.inner.catalog.generated_array_name_impl(element)
    }

    fn local_type_references(&self) -> Vec<TypeReference> {
        self.inner.catalog.local_type_references()
    }

    fn type_references(&self) -> Vec<TypeReference> {
        self.inner.catalog.type_references()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.inner.catalog.builtin_type_ordered(name)
    }

    fn get_type_impl(&self, key: &FullName) -> Option<&Type> {
        self.inner.catalog.get_type_impl(key)
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        self.inner.catalog.array_type_by_catalog_name(key)
    }

    fn builtin_array_catalog_name(&self, element: &FullName) -> Option<FullName> {
        self.inner.catalog.builtin_array_catalog_name(element)
    }

    fn get_array_item_type(&self, type_name: &TypeReference) -> Option<TypeReference> {
        self.inner.catalog.get_array_item_type(type_name)
    }
}

#[cfg(test)]
mod creation_location_tests {
    // Exercise DDL analysis, layered catalog lookup, and relation-backed types together.
    use crate::{
        context::{BaseParseContext, ParseContext, TypeInfoRead},
        names::FullName,
        test_helpers::{
            apply_located_ownership_sql, apply_ownership_sql, ownership_context, schema_layer,
        },
    };
    use std::path::Path;

    #[rstest::rstest]
    #[case::enumeration("CREATE TYPE public.\"Sample\" AS ENUM ('open')")]
    #[case::composite("CREATE TYPE public.\"Sample\" AS (id integer)")]
    #[case::domain("CREATE DOMAIN public.\"Sample\" AS integer")]
    #[case::table("CREATE TABLE public.\"Sample\" (id integer)")]
    #[case::view("CREATE VIEW public.\"Sample\" AS SELECT 1 AS id")]
    #[case::materialized_view("CREATE MATERIALIZED VIEW public.\"Sample\" AS SELECT 1 AS id")]
    fn retained_type_location_covers_the_whole_statement(
        #[case] create: &str,
    ) -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let context = schema_layer(Path::new("types.sql"), &inventory);
        let prefix = "-- définition\n";
        let source = format!("{prefix}{create};");
        let context = apply_located_ownership_sql(context, &source, create)?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let context = context.freeze();
        assert!(
            context
                .get_type_impl(&FullName::with_schema("public", "Sample"))
                .is_some()
        );
        for name in ["Sample", "_Sample"] {
            let location = context
                .type_creation_location(&FullName::with_schema("public", name))
                .unwrap();
            assert_eq!(location.source_path(), Path::new("types.sql"));
            assert_eq!(location.span().offset(), prefix.len());
            assert_eq!(location.span().len(), create.len());
        }
        Ok(())
    }

    #[rstest::rstest]
    #[case::enum_owner(
        "CREATE TYPE public.t AS ENUM ('open')",
        "ALTER TYPE public.t OWNER TO alice",
        "t"
    )]
    #[case::table_rename(
        "CREATE TABLE public.t (id integer)",
        "ALTER TABLE public.t RENAME TO renamed",
        "renamed"
    )]
    fn layer_changes_preserve_origin(
        #[case] create: &str,
        #[case] alter: &str,
        #[case] destination: &str,
    ) -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let base = schema_layer(Path::new("base.sql"), &inventory);
        let base = apply_located_ownership_sql(base, create, create)?.freeze();
        let layer = schema_layer(Path::new("layer.sql"), &base);
        let layer = apply_located_ownership_sql(layer, alter, alter)?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());
        let alias = format!("_{destination}");
        for (context, names) in [
            (&base, ["t", "_t"]),
            (&layer.freeze(), [destination, alias.as_str()]),
        ] {
            for name in names {
                let location = context
                    .type_creation_location(&FullName::with_schema("public", name))
                    .unwrap();
                assert_eq!(location.source_path(), Path::new("base.sql"));
                assert_eq!(location.span().offset(), 0);
                assert_eq!(location.span().len(), create.len());
            }
        }
        Ok(())
    }

    #[test]
    fn recreating_a_view_establishes_a_new_row_type_origin() -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let context = schema_layer(Path::new("base.sql"), &inventory);
        let create = "CREATE VIEW public.v AS SELECT 1 AS id";
        let context = apply_located_ownership_sql(context, create, create)?.freeze();
        let layer = schema_layer(Path::new("layer.sql"), &context);
        let drop = "DROP VIEW public.v";
        let recreate = "CREATE VIEW public.v AS SELECT 2 AS new_id";
        let source = format!("{drop};\n{recreate};");
        let layer = apply_located_ownership_sql(layer, &source, drop)?;
        let names = ["v", "_v"].map(|name| FullName::with_schema("public", name));
        for name in &names {
            assert!(layer.type_creation_location(name).is_none());
        }
        let layer = apply_located_ownership_sql(layer, &source, recreate)?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());
        for name in &names {
            let location = layer.type_creation_location(name).unwrap();
            assert_eq!(location.source_path(), Path::new("layer.sql"));
            assert_eq!(location.span().offset(), drop.len() + 2);
            assert_eq!(location.span().len(), recreate.len());
            assert_eq!(
                context.type_creation_location(name).unwrap().source_path(),
                Path::new("base.sql")
            );
        }
        Ok(())
    }

    #[test]
    fn types_without_origin_have_no_location() -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let context = schema_layer(Path::new("source.sql"), &inventory);
        let context =
            apply_ownership_sql(context, "CREATE TYPE public.e AS ENUM ('open')")?.into_context();
        for (schema, name) in [("pg_catalog", "int4"), ("public", "e"), ("public", "_e")] {
            assert!(
                context
                    .type_creation_location(&FullName::with_schema(schema, name))
                    .is_none()
            );
        }
        Ok(())
    }
}

impl TypeInfoWrite for SchemaFileContext {
    fn apply_drop_type(mut self, drop: &DropType) -> Result<Self, AnalysisError> {
        if !drop.applicable() {
            return Ok(self);
        }
        let source = DependencyRemovalSource::from_type_drop(drop.source());
        self.apply_dependency_removals(drop.dependency_removals(), source)?;
        for id in drop.roots() {
            self.inner.catalog.remove_named_type(*id, source);
        }
        Ok(self)
    }

    fn insert_table_ref_type(&mut self, name: &TableName, id: TableId) {
        let installed = Type::from_table(name, id, self);
        self.inner
            .catalog
            .vacate_generated_array_name(name.full_name());
        self.inner.catalog.types.insert_table_ref(name, installed);
        self.inner
            .catalog
            .register_row_type_dependency(name.full_name(), id);
    }

    fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &CreateCompositeType,
    ) {
        let installed = Type::from_composite(create_comp_type, self);
        self.inner.catalog.vacate_generated_array_name(name);
        self.inner.catalog.renamed_relations.remove(name);
        self.inner
            .catalog
            .types
            .insert_create_composite_type(name, &installed);
        self.inner
            .catalog
            .objects
            .insert(&name.to_string(), Kind::composite_type());
        self.inner.catalog.register_composite_owner(name);
        self.inner
            .catalog
            .register_column_types(name, &installed.get_composite_type_columns());
        self.inner.catalog.register_array_dependency(name);
        self.inner.catalog.register_composite_collations(
            name,
            installed.as_composite().expect("composite declaration"),
        );
        self.inner.catalog.register_type_namespace(name);
        self.record_named_extension_member(ObjectKind::TYPE, name);
    }

    fn insert_create_domain(&mut self, name: &FullName, create_domain: &CreateDomain) {
        let installed = Type::from_domain(create_domain, self);
        self.inner.catalog.vacate_generated_array_name(name);
        self.inner
            .catalog
            .types
            .insert_create_domain(name, &installed);
        let dependent = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false));
        self.inner.catalog.clear_dependency_sources(&dependent);
        let domain = installed.as_domain().expect("domain declaration");
        if let Some(base) = domain.base_type() {
            self.inner.catalog.register_named_type_base(name, base);
        }
        if let Some(lookup) = domain.declaration_collation().lookup()
            && let Some(collation) = lookup.resolved_name()
        {
            self.inner
                .catalog
                .register_domain_collation(name, collation);
        }
        self.inner.catalog.register_array_dependency(name);
        self.inner.catalog.register_type_namespace(name);
        self.record_named_extension_member(ObjectKind::DOMAIN, name);
    }

    fn insert_shell_or_base_type(&mut self, name: &FullName, definition: &TypeDefinition) {
        let definition = Type::from_base(name, definition, self);
        let catalog = &mut self.inner.catalog;
        catalog.vacate_generated_array_name(name);
        catalog.types.store_definition(name, definition.clone());
        if let Some(options) = definition.base_type_options()
            && let Some(Some(reference)) = options.element()
        {
            catalog.register_named_type_base(name, reference);
        }
        if definition.is_shell() {
            self.inner.catalog.register_type_namespace(name);
            self.record_named_extension_member(ObjectKind::TYPE, name);
        } else if definition.has_postgres_array_type() {
            self.inner.catalog.register_array_dependency(name);
        }
    }

    fn rename_type(&mut self, old: &FullName, new: &FullName) -> Result<(), AnalysisError> {
        let Some(mut definition) = self.get_type_impl(old).cloned() else {
            return AnalysisError::raise_unexpected_none("validated type rename");
        };
        let is_composite = definition.is_composite_type();
        let kind = if definition.is_domain() {
            ObjectKind::DOMAIN
        } else {
            ObjectKind::TYPE
        };
        let original = TableName::from(old.clone());
        let destination = TableName::from(new.clone());
        let updates = RenameUpdates::prepare_type(self, &original, &destination)?;

        definition.extend_applied_alter_locations(
            self.get_source_path_with_span()
                .map_or(&[], std::slice::from_ref),
        );

        let catalog = &mut self.inner.catalog;
        catalog.vacate_generated_array_name(new);
        catalog.types.rekey(old, new)?;
        catalog.types.store_definition(new, definition.clone());
        catalog.rename_generated_array(new);
        if is_composite {
            catalog.renamed_relations.insert(old.clone());
            catalog.renamed_relations.remove(new);
            catalog
                .objects
                .insert(&new.to_string(), Kind::composite_type());
        }
        catalog.rename_extension_member(kind, old, new);
        updates.commit(catalog);
        Ok(())
    }

    fn move_type_to_schema(
        &mut self,
        id: TypeId,
        new: &FullName,
        array_destination: Option<&FullName>,
    ) -> Result<(), AnalysisError> {
        let (old, definition) = self
            .type_declaration_impl(id)
            .expect("validated type schema move identity");
        let old = old.clone();
        let mut definition = definition.clone();
        definition.extend_applied_alter_locations(
            self.get_source_path_with_span()
                .map_or(&[], std::slice::from_ref),
        );

        let catalog = &mut self.inner.catalog;
        let kind = if definition.is_domain() {
            ObjectKind::DOMAIN
        } else {
            ObjectKind::TYPE
        };
        catalog.types.rekey(&old, new)?;
        if definition.is_composite_type() {
            catalog.renamed_relations.insert(old.clone());
            catalog.renamed_relations.remove(new);
            catalog
                .objects
                .insert(&new.to_string(), Kind::composite_type());
        }
        catalog.types.store_definition(new, definition);
        catalog.move_type_namespace(&old, new, id, array_destination);
        catalog.rename_extension_member(kind, &old, new);
        Ok(())
    }

    fn replace_type_settings(&mut self, name: &FullName, definition: &Type) {
        self.inner
            .catalog
            .store_type_definition(name, definition.clone());
    }

    fn insert_create_enum(&mut self, name: &FullName, create_enum: &CreateEnum) {
        let installed = Type::from_enum(name, create_enum, self);
        self.inner.catalog.vacate_generated_array_name(name);
        self.inner.catalog.types.insert_create_enum(name, installed);
        self.inner.catalog.register_array_dependency(name);
        self.inner.catalog.register_type_namespace(name);
        self.record_named_extension_member(ObjectKind::TYPE, name);
    }
}

#[cfg(test)]
mod type_schema_move_tests {
    use crate::{
        context::{BaseParseContext, ParseContext, TypeInfoRead, dependency::DependencyIdentity},
        names::{FullName, SchemaName},
        sem::{SemAst, TypeReference},
        test_helpers::{apply, apply_ownership_sql, postgres, schema_creation_child},
    };

    #[test]
    fn moves_only_catalog_bindings_and_namespace_dependency() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA source;
             CREATE SCHEMA destination;
             CREATE TYPE source.shade AS ENUM ('blue');
             CREATE TYPE source._shade AS ENUM ('occupied');
             CREATE TABLE public.items (shade source.shade, shades source.shade[]);",
        )?
        .freeze();
        let old = FullName::with_schema("source", "shade");
        let new = FullName::with_schema("destination", "shade");
        let id = parent.type_id_impl(&old).unwrap();
        let old_array = parent.generated_array_name_impl(id).unwrap();
        assert_ne!(old_array.name().as_str(), "_shade");
        let new_array = old_array.replace_schema(&SchemaName::from("destination"));
        let scalar = DependencyIdentity::Type(TypeReference::bound(id, false));
        let array = DependencyIdentity::Type(TypeReference::bound(id, true));
        let source = DependencyIdentity::Schema("source".into());
        let destination = DependencyIdentity::Schema("destination".into());

        let child = apply(
            schema_creation_child(parent.clone()),
            "ALTER TYPE source.shade SET SCHEMA destination;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(child.type_id_impl(&old), None);
        assert_eq!(child.type_id_impl(&new), Some(id));
        assert_eq!(child.array_type_by_catalog_name(old_array), None);
        assert_eq!(
            child.array_type_by_catalog_name(&new_array),
            Some(TypeReference::bound(id, true))
        );
        assert_eq!(
            child.registered_dependents(&scalar).len(),
            parent.registered_dependents(&scalar).len()
        );
        assert_eq!(
            child.registered_dependents(&array).len(),
            parent.registered_dependents(&array).len()
        );
        assert_eq!(
            child.dependency_targets(&array),
            parent.dependency_targets(&array)
        );
        assert!(!child.dependency_targets(&scalar).contains(&source));
        assert!(child.dependency_targets(&scalar).contains(&destination));
        assert!(parent.dependency_targets(&scalar).contains(&source));
        assert_eq!(parent.type_id_impl(&old), Some(id));
        assert_eq!(
            parent.array_type_by_catalog_name(old_array),
            Some(TypeReference::bound(id, true))
        );

        let child = apply(child, "DROP SCHEMA source CASCADE;")?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(child.type_id_impl(&new), Some(id));
        let child = apply(child, "DROP SCHEMA destination CASCADE;")?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(child.type_id_impl(&new), None);
        Ok(())
    }

    #[test]
    fn array_collision_leaves_both_bindings_at_source() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA destination;
             CREATE TYPE public.shade AS ENUM ('blue');
             CREATE TYPE destination._shade AS ENUM ('occupied');",
        )?
        .freeze();
        let old = FullName::with_schema("public", "shade");
        let new = FullName::with_schema("destination", "shade");
        let id = parent.type_id_impl(&old).unwrap();
        let array = FullName::with_schema("public", "_shade");
        let result = apply_ownership_sql(
            schema_creation_child(parent),
            "ALTER TYPE public.shade SET SCHEMA destination;",
        )?;
        assert!(matches!(result.ast(), SemAst::RenameType(change)
            if change.destination().is_none() && change.rejection().is_some()));
        let child = result.into_context();
        assert_eq!(child.problems()[0].code(), "query_analysis");
        assert_eq!(child.type_id_impl(&old), Some(id));
        assert_eq!(child.type_id_impl(&new), None);
        assert_eq!(
            child.array_type_by_catalog_name(&array),
            Some(TypeReference::bound(id, true))
        );

        let child = apply(
            child,
            "CREATE TABLE public.after_rejection (value public.shade);",
        )?;
        assert_eq!(child.problems().len(), 1);
        assert_eq!(child.type_id_impl(&old), Some(id));
        Ok(())
    }
}

#[cfg(test)]
mod drop_type_extension_tests {
    use crate::{
        context::{CastInfoRead, ExtensionInfoRead, ParseContext, TypeInfoRead},
        names::FullName,
        sem::{OwnershipIdentity, TypeReference},
        test_helpers,
    };

    #[test]
    fn type_drop_follows_cast_membership_across_catalog_layers() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE EXTENSION ext;
             CREATE TYPE public.src AS ENUM ('ok');
             CREATE TYPE public.dst AS ENUM ('ok');
             CREATE CAST (public.src AS public.dst) WITH INOUT;
             ALTER EXTENSION ext ADD CAST (public.src AS public.dst);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let src_name = FullName::with_schema("public", "src");
        let dst_name = FullName::with_schema("public", "dst");
        let src = TypeReference::bind_catalog_name(&parent, &src_name, false).unwrap();
        let dst = TypeReference::bind_catalog_name(&parent, &dst_name, false).unwrap();
        let member = OwnershipIdentity::cast(&[Some(src.clone()), Some(dst.clone())]);
        let parent = parent.freeze();

        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE public.dst RESTRICT;",
        )?;
        assert_eq!(restricted.problems()[0].code(), "drop_type_dependency");
        assert!(restricted.get_type_impl(&dst_name).is_some());
        assert!(restricted.has_declared_cast(&src, &dst));
        assert_eq!(restricted.extension_membership(&member), Some("ext"));
        assert!(restricted.extension_exists("ext"));

        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE public.dst CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        let cascaded = cascaded.freeze();
        assert!(cascaded.get_type_impl(&src_name).is_some());
        assert!(cascaded.get_type_impl(&dst_name).is_none());
        assert!(!cascaded.has_declared_cast(&src, &dst));
        assert_eq!(cascaded.extension_membership(&member), None);
        assert!(!cascaded.extension_exists("ext"));

        assert!(parent.get_type_impl(&dst_name).is_some());
        assert!(parent.has_declared_cast(&src, &dst));
        assert_eq!(parent.extension_membership(&member), Some("ext"));
        assert!(parent.extension_exists("ext"));
        Ok(())
    }
}

#[cfg(test)]
mod type_rename_tests {
    use crate::{
        catalog_objects::Type,
        context::{
            BaseParseContext, ParseContext, TableInfoRead, TypeInfoRead,
            dependency::DependencyIdentity,
        },
        names::FullName,
        sem::{SemAst, TypeReference},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[test]
    fn failed_binding_stays_failed_after_a_declaration_is_created() -> testresult::TestResult {
        let parent = test_helpers::postgres("")?.freeze();
        let context = test_helpers::schema_creation_child(parent);
        let name = FullName::with_schema("public", "later");
        let written = TypeReference::from_full_name(name);
        let analyzed = apply_ownership_sql(context, "SELECT NULL::public.later")?;
        assert!(
            analyzed
                .context()
                .problems()
                .iter()
                .any(|problem| { problem.code() == "parameter_constraint" })
        );
        let select = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let failed = select
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap()
            .get_type()
            .unwrap();
        assert!(failed.binding_failed());

        let child = apply_ownership_sql(
            analyzed.into_context(),
            "CREATE TYPE public.later AS ENUM ('value')",
        )?
        .into_context();
        let bound = child.resolve_bound_type(&written).unwrap();
        assert_eq!(failed.bind_in(&child), failed);
        assert!(failed.definition_from_catalog(&child).is_none());
        assert!(!child.same_catalog_type(&failed, &bound));
        Ok(())
    }

    #[rstest::rstest]
    // Timed-out range case removed in 39d23cc8de8ff55b0a6e3887059f6bf7834408dd.
    #[case::multirange("int4multirange", false, true)]
    fn range_family_classification_survives_catalog_binding(
        #[case] name: &str,
        #[case] range: bool,
        #[case] multirange: bool,
    ) -> testresult::TestResult {
        use crate::test_helpers::heavy;
        let context = test_helpers::schema_creation_child(heavy::selected_root()?);
        let reference = context
            .resolve_bound_type(&TypeReference::from_master_type_name(name))
            .unwrap();
        assert!(matches!(reference, TypeReference::Bound(_)));
        assert_eq!(reference.is_range(&context), range);
        assert_eq!(reference.is_multi_range(&context), multirange);
        assert!(!reference.array_type().is_range(&context));
        assert!(!reference.array_type().is_multi_range(&context));
        let range_argument = TypeReference::from_master_type_name("anyrange");
        let multirange_argument = TypeReference::from_master_type_name("anymultirange");
        assert_eq!(
            reference.is_binary_coercible_to(&range_argument, &context),
            range
        );
        assert_eq!(
            reference.is_binary_coercible_to(&multirange_argument, &context),
            multirange
        );

        Ok(())
    }

    #[test]
    fn type_identity_survives_copy_up_rename_and_old_name_reuse() -> testresult::TestResult {
        let parent = test_helpers::postgres("CREATE TYPE public.mood AS ENUM ('ok');")?.freeze();
        let child = test_helpers::schema_creation_child(parent.clone());
        let mood = FullName::with_schema("public", "mood");
        let state = FullName::with_schema("public", "state");
        let original = parent.type_id_impl(&mood).unwrap();
        let reference = TypeReference::bind_catalog_name(&child, &mood, false).unwrap();

        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood ADD VALUE 'other'")?.into_context();
        assert_eq!(child.type_id_impl(&mood), Some(original));
        assert_ne!(
            reference.bound_definition(&child),
            parent.get_type_impl(&mood)
        );

        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        assert_eq!(child.type_id_impl(&state), Some(original));
        assert_eq!(reference.effective_name(&child), Some(&state));
        assert_eq!(
            child.get_type_impl(&state).unwrap().full_name(),
            Some(&mood)
        );
        assert_eq!(
            reference.bound_definition(&child),
            child.get_type_impl(&state)
        );
        assert_eq!(child.type_id_impl(&mood), None);

        let child = apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('replacement')")?
            .into_context();
        assert_ne!(child.type_id_impl(&mood).unwrap(), original);
        let replacement = TypeReference::bind_catalog_name(&child, &mood, false).unwrap();
        assert_ne!(reference, replacement);
        assert_eq!(reference.array_type().element_type(), reference);
        assert!(serde_json::to_value(&reference).is_err());
        let independent = test_helpers::postgres("CREATE TYPE public.state AS ENUM ('ok');")?;
        assert_eq!(reference.effective_name(&independent), None);
        assert_eq!(reference.bound_definition(&independent), None);
        assert_ne!(
            TypeReference::bind_catalog_name(&independent, &state, false),
            Some(reference.clone())
        );
        assert_eq!(parent.type_id_impl(&mood), Some(original));
        assert_eq!(parent.type_id_impl(&state), None);
        assert_eq!(parent.type_reference_name(&replacement), None);
        let sibling = test_helpers::schema_creation_child(parent.clone()).freeze();
        let frozen_child = child.freeze();
        assert_eq!(parent.type_reference_name(&reference), Some(&mood));
        assert_eq!(sibling.type_reference_name(&reference), Some(&mood));
        assert_eq!(frozen_child.type_reference_name(&reference), Some(&state));
        Ok(())
    }

    #[test]
    fn shell_at_reused_name_has_a_new_identity_in_child_catalog() -> testresult::TestResult {
        let parent = test_helpers::postgres("CREATE TYPE public.mood AS ENUM ('ok');")?.freeze();
        let mood = FullName::with_schema("public", "mood");
        let state = FullName::with_schema("public", "state");
        let original = parent.type_id_impl(&mood).unwrap();
        let child = test_helpers::schema_creation_child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        let child = apply_ownership_sql(child, "CREATE TYPE public.mood")?.into_context();
        assert_ne!(child.type_id_impl(&mood).unwrap(), original);
        assert_eq!(child.type_id_impl(&state), Some(original));
        assert_eq!(parent.type_id_impl(&mood), Some(original));
        Ok(())
    }

    #[test]
    fn replacing_inherited_view_preserves_generated_array_binding() -> testresult::TestResult {
        let parent = test_helpers::postgres("CREATE VIEW public.v AS SELECT 1 AS id;")?.freeze();
        let array = FullName::with_schema("public", "_v");
        let original = parent.array_type_by_catalog_name(&array).unwrap();
        let child = test_helpers::schema_creation_child(parent.clone());
        let result =
            apply_ownership_sql(child, "CREATE OR REPLACE VIEW public.v AS SELECT 2 AS id")?;
        assert!(result.context().problems().is_empty());
        let child = result.into_context();
        assert_eq!(
            child.array_type_by_catalog_name(&array),
            Some(original.clone())
        );
        assert_eq!(parent.array_type_by_catalog_name(&array), Some(original));
        Ok(())
    }

    #[rstest::rstest]
    #[case::inherited(true)]
    #[case::local(false)]
    fn renamed_argument_type_keeps_dropped_routine_masked(
        #[case] inherited: bool,
    ) -> testresult::TestResult {
        use crate::context::OwnershipInfoRead;

        let declaration = "CREATE FUNCTION public.f(public.mood) RETURNS integer
            LANGUAGE sql IMMUTABLE AS 'SELECT 1';";
        let mut schema = "CREATE TYPE public.mood AS ENUM ('ok');".to_owned();
        if inherited {
            schema.push_str(declaration);
        }
        let parent = test_helpers::postgres(&schema)?.freeze();
        let mut child = test_helpers::schema_creation_child(parent.clone());
        if !inherited {
            child = apply_ownership_sql(child, declaration)?.into_context();
        }
        let name = FullName::with_schema("public", "f");
        assert_eq!(child.routine_definitions(&name).len(), 1);
        for ddl in [
            "DROP FUNCTION public.f(public.mood)",
            "ALTER TYPE public.mood RENAME TO state",
            "CREATE TYPE public.mood AS ENUM ('new')",
        ] {
            let result = apply_ownership_sql(child, ddl)?;
            assert!(result.context().problems().is_empty());
            child = result.into_context();
            assert!(child.routine_definitions(&name).is_empty());
        }
        let child = apply_ownership_sql(child, declaration)?.into_context();
        assert_eq!(child.routine_definitions(&name).len(), 1);
        let current = TypeReference::bind_catalog_name(
            &child,
            &FullName::with_schema("public", "mood"),
            false,
        )
        .unwrap();
        let previous = TypeReference::bind_catalog_name(
            &child,
            &FullName::with_schema("public", "state"),
            false,
        )
        .unwrap();
        assert!(child.find_exact_function(&name, &[Some(current)]).is_some());
        assert!(
            child
                .find_exact_function(&name, &[Some(previous)])
                .is_none()
        );
        assert_eq!(
            parent.routine_definitions(&name).len(),
            usize::from(inherited)
        );
        Ok(())
    }

    #[test]
    fn rejected_rename_preserves_catalog_and_history() -> testresult::TestResult {
        let original = test_helpers::postgres(
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE TYPE public.target AS ENUM ('other');
             ALTER TYPE public.mood RENAME TO state;",
        )?;
        let name = FullName::with_schema("public", "state");
        let destination = FullName::with_schema("public", "target");
        let history = original
            .get_type_impl(&name)
            .unwrap()
            .applied_alter_locations()
            .to_vec();
        assert_eq!(history.len(), 1);
        let original = original.freeze();
        let child = test_helpers::schema_creation_child(original.clone());
        let result = apply_ownership_sql(child, "ALTER TYPE public.state RENAME TO target")?;
        assert!(matches!(result.ast(), SemAst::RenameType(rename)
            if rename.rejection() == Some("type rename destination already exists")));
        let child = result.into_context();
        assert_eq!(child.problems().len(), 1);
        for key in [&name, &destination] {
            let unchanged = original.get_type_impl(key).unwrap();
            let current = child.get_type_impl(key).unwrap();
            assert_eq!(current, unchanged);
            let locations = |definition: &Type| {
                definition
                    .applied_alter_locations()
                    .iter()
                    .map(|location| {
                        (
                            location.source_path().to_owned(),
                            location.span().offset(),
                            location.span().len(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(locations(current), locations(unchanged));
        }
        Ok(())
    }

    #[test]
    fn retained_base_type_element_follows_renamed_type() -> testresult::TestResult {
        let context = test_helpers::table_layer(true)?;
        let context =
            apply_ownership_sql(context, "CREATE TYPE public.label AS ENUM ('ok')")?.into_context();
        let context = apply_ownership_sql(context, "CREATE TYPE public.custom")?.into_context();
        let context = apply_ownership_sql(context,
            "CREATE TYPE public.custom (INPUT = custom_in, OUTPUT = custom_out, SUBSCRIPT = pg_catalog.jsonb_subscript_handler, ELEMENT = public.label[])",
        )?.into_context();
        let context = apply_ownership_sql(context, "ALTER TYPE public.label RENAME TO renamed")?
            .into_context();
        let context = apply_ownership_sql(context, "CREATE TYPE public.label AS ENUM ('other')")?
            .into_context();
        let definition = context
            .get_type_impl(&FullName::with_schema("public", "custom"))
            .unwrap();
        let expected = TypeReference::bind_catalog_name(
            &context,
            &FullName::with_schema("public", "renamed"),
            true,
        )
        .unwrap();
        assert_eq!(
            definition.base_type_options().unwrap().element(),
            Some(Some(&expected))
        );
        Ok(())
    }

    #[test]
    fn old_name_reuse_preserves_bound_references_and_dependencies() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TYPE public.mood AS ENUM ('a');
             CREATE DOMAIN public.feeling AS public.mood;
             CREATE TABLE public.items (m public.mood, ms public.mood[]);
             ALTER TYPE public.mood RENAME TO state;
             CREATE TYPE public.mood AS ENUM ('different');",
        )?;
        let old = FullName::with_schema("public", "mood");
        let new = FullName::with_schema("public", "state");
        let domain = FullName::with_schema("public", "feeling");
        let table = FullName::with_schema("public", "items");
        for (column, array) in [("m", false), ("ms", true)] {
            let dependent = DependencyIdentity::TableColumn(
                TableInfoRead::get_table_impl(&context, &table)
                    .unwrap()
                    .id(),
                column.into(),
            );
            let renamed = DependencyIdentity::Type(
                TypeReference::bind_catalog_name(&context, &new, array).unwrap(),
            );
            let previous = DependencyIdentity::Type(
                TypeReference::bind_catalog_name(&context, &old, array).unwrap(),
            );
            let dependencies = context.direct_dependencies(&dependent);
            assert_eq!(dependencies.len(), 1);
            assert_eq!(dependencies[0].target(), &renamed);
            assert!(
                context
                    .direct_dependents(&renamed)
                    .contains(&dependencies[0])
            );
            assert!(
                !context
                    .direct_dependents(&previous)
                    .contains(&dependencies[0])
            );
        }
        let scalar = DependencyIdentity::Type(
            TypeReference::bind_catalog_name(&context, &new, false).unwrap(),
        );
        let array = DependencyIdentity::Type(
            TypeReference::bind_catalog_name(&context, &new, true).unwrap(),
        );
        assert!(
            context
                .direct_dependencies(&array)
                .iter()
                .any(|edge| edge.target() == &scalar)
        );
        let domain = DependencyIdentity::Type(
            TypeReference::bind_catalog_name(&context, &domain, false).unwrap(),
        );
        assert!(
            context
                .direct_dependencies(&domain)
                .iter()
                .any(|edge| edge.target() == &scalar)
        );
        assert_eq!(
            context.array_type_by_catalog_name(&FullName::with_schema("public", "_state")),
            Some(TypeReference::bind_catalog_name(&context, &new, true).unwrap())
        );
        Ok(())
    }
}

#[cfg(test)]
mod shell_membership_tests {
    use crate::{
        ast::ObjectKind,
        context::{ExtensionInfoRead, TypeInfoRead, TypeInfoWrite},
        names::FullName,
        sem::{OwnershipIdentity, TypeCategory, TypeDefinition},
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn completing_shell_preserves_extension_membership() -> testresult::TestResult {
        let mut context = ownership_context();
        context.enter_extension_script("original_ext", Some("public"));
        let mut context = apply_ownership_sql(context, "CREATE TYPE public.demo")?.into_context();
        let name = FullName::with_schema("public", "demo");
        let identity = OwnershipIdentity::named(ObjectKind::TYPE, &name);
        assert_eq!(
            context.extension_membership(&identity),
            Some("original_ext")
        );

        let shell_id = context.type_id_impl(&name).unwrap();
        context.enter_extension_script("other_ext", Some("public"));
        let category = TypeCategory::try_from('U').expect("valid category");
        context.insert_shell_or_base_type(&name, &TypeDefinition::base(&name, category, false));
        assert_eq!(
            context.extension_membership(&identity),
            Some("original_ext")
        );
        assert_eq!(context.type_id_impl(&name), Some(shell_id));
        assert_eq!(context.extension_membership_history(&identity).len(), 1);
        Ok(())
    }
}
