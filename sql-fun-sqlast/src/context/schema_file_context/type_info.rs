use crate::{
    TrieMap,
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, TypeInfoRead, TypeInfoWrite,
        dependency::DependencyIdentity,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, TableName},
    sem::{CreateCompositeType, CreateDomain, CreateEnum, Kind, TypeDefinition, TypeReference},
};

impl TypeInfoRead for SchemaCatalog {
    fn local_type_references(&self) -> Vec<TypeReference> {
        self.types.defined_type_references().collect()
    }

    fn type_references(&self) -> Vec<TypeReference> {
        let mut types = self.base.type_references();
        types.extend(self.types.cast_source_types());
        types.retain(|ty| {
            ty.type_definition().is_some()
                || ty
                    .full_name()
                    .is_none_or(|name| !self.renamed_types.contains(name))
        });
        types.sort_by_cached_key(|ty| format!("{ty:?}"));
        types.dedup();
        types
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.base.builtin_type_ordered(name)
    }

    fn get_type_impl(&self, key: &FullName) -> Option<&TypeDefinition> {
        if self.renamed_types.contains(key) {
            return None;
        }
        self.types.get_type_impl(key, &self.base)
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        if let Some(reference) = self.base.array_type_by_catalog_name(key)
            && reference
                .full_name()
                .is_none_or(|name| !self.renamed_types.contains(name))
        {
            return Some(reference);
        }
        if Dialect::from(self.metadata()) != Dialect::postgres()
            || self.get_type_impl(key).is_some()
        {
            return None;
        }
        self.types.generated_array_type(key, &self.renamed_types)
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
    fn local_type_references(&self) -> Vec<TypeReference> {
        self.inner.catalog.local_type_references()
    }

    fn type_references(&self) -> Vec<TypeReference> {
        self.inner.catalog.type_references()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.inner.catalog.builtin_type_ordered(name)
    }

    fn get_type_impl(&self, key: &FullName) -> Option<&TypeDefinition> {
        self.inner.catalog.get_type_impl(key)
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        self.inner.catalog.array_type_by_catalog_name(key)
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
            ownership::{apply_located_ownership_sql, apply_ownership_sql, ownership_context},
            schema_layer,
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
    fn insert_table_ref_type(&mut self, name: &TableName) {
        self.inner.catalog.renamed_types.remove(name.full_name());
        self.inner.catalog.types.insert_table_ref(name);
        self.inner
            .catalog
            .register_row_type_dependency(name.full_name());
    }

    fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &CreateCompositeType,
    ) {
        self.inner.catalog.renamed_types.remove(name);
        self.inner
            .catalog
            .types
            .insert_create_composite_type(name, create_comp_type);
        self.inner.catalog.view_tombstones.remove(name);
        self.inner
            .catalog
            .objects
            .insert(&name.to_string(), Kind::composite_type());
        self.inner.catalog.register_composite_owner(name);
        self.inner
            .catalog
            .register_column_types(name, &create_comp_type.get_column_collection());
        self.inner.catalog.register_array_dependency(name, false);
        self.record_named_extension_member(ObjectKind::TYPE, name);
    }

    fn insert_create_domain(&mut self, name: &FullName, create_domain: &CreateDomain) {
        self.inner.catalog.renamed_types.remove(name);
        self.inner
            .catalog
            .types
            .insert_create_domain(name, create_domain);
        let dependent = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false));
        self.inner.catalog.clear_dependency_sources(&dependent);
        if let Some(base) = create_domain.base_type() {
            self.inner.catalog.register_type_reference(&dependent, base);
        }
        self.inner.catalog.register_array_dependency(name, false);
        self.record_named_extension_member(ObjectKind::DOMAIN, name);
    }

    fn insert_shell_or_base_type(&mut self, name: &FullName, definition: &TypeDefinition) {
        self.inner.catalog.renamed_types.remove(name);
        self.inner
            .catalog
            .types
            .replace_definition(name, definition);
        if definition.is_shell() {
            self.record_named_extension_member(ObjectKind::TYPE, name);
        } else if definition.has_postgres_array_type() {
            self.inner.catalog.register_array_dependency(name, false);
        }
    }

    fn replace_type_settings(&mut self, name: &FullName, definition: &TypeDefinition) {
        self.inner
            .catalog
            .types
            .replace_definition(name, definition);
    }

    fn insert_create_enum(&mut self, name: &FullName, create_enum: &CreateEnum) {
        self.inner.catalog.renamed_types.remove(name);
        self.inner
            .catalog
            .types
            .insert_create_enum(name, create_enum);
        self.inner.catalog.register_array_dependency(name, false);
        self.record_named_extension_member(ObjectKind::TYPE, name);
    }
}

#[cfg(test)]
mod shell_membership_tests {
    use crate::{
        ast::ObjectKind,
        context::{ExtensionInfoRead, TypeInfoWrite},
        names::FullName,
        sem::{OwnershipIdentity, TypeDefinition, pg_type::TypeCategory},
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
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

        context.enter_extension_script("other_ext", Some("public"));
        let category = TypeCategory::try_from('U').expect("valid category");
        context.insert_shell_or_base_type(&name, &TypeDefinition::base(&name, category, false));
        assert_eq!(
            context.extension_membership(&identity),
            Some("original_ext")
        );
        assert_eq!(context.extension_membership_history(&identity).len(), 1);
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct TypeDefinitionCollection(TrieMap<TypeDefinition>);

impl TypeDefinitionCollection {
    pub(super) fn visit_names(&self, mut visit: impl FnMut(&FullName)) {
        for (_, definition) in self.0.iter() {
            if let Some(name) = definition.full_name() {
                visit(name);
            }
        }
    }

    fn generated_array_type(
        &self,
        key: &FullName,
        renamed_types: &std::collections::HashSet<FullName>,
    ) -> Option<TypeReference> {
        let alias = key.name().as_str().strip_prefix('_')?;
        let mut matches = self.0.iter().filter_map(|(_, definition)| {
            let name = definition.full_name()?;
            if name.schema() != key.schema()
                || name.catalog() != key.catalog()
                || !definition.has_postgres_array_type()
                || renamed_types.contains(name)
            {
                return None;
            }
            let element = name.name().as_str();
            // PostgreSQL reserves one byte of its 63-byte identifier for the prefix.
            let mut end = element.len().min(62);
            while !element.is_char_boundary(end) {
                end -= 1;
            }
            if alias == &element[..end] {
                Some(TypeReference::concrete_type_ref(name, true))
            } else {
                None
            }
        });
        let result = matches.next()?;
        if matches.next().is_none() {
            Some(result)
        } else {
            None
        }
    }

    pub(super) fn replace_definition(&mut self, key: &FullName, definition: &TypeDefinition) {
        self.0.insert(&key.to_string(), definition.clone());
    }

    fn defined_type_references(&self) -> impl Iterator<Item = TypeReference> + '_ {
        self.0.iter().filter_map(|(_, definition)| {
            let name = definition.full_name().filter(|_| !definition.is_shell())?;
            Some(TypeReference::concrete_type_ref(name, false))
        })
    }

    fn cast_source_types(&self) -> Vec<TypeReference> {
        self.defined_type_references()
            .flat_map(|source| [source.clone(), source.array_type()])
            .collect()
    }

    pub(super) fn get_type_impl<'a, TBaseContext>(
        &'a self,
        key: &FullName,
        base: &'a TBaseContext,
    ) -> Option<&'a TypeDefinition>
    where
        TBaseContext: BaseParseContext + std::fmt::Debug,
    {
        if let Some(v) = self.0.get(&key.to_string()) {
            Some(v)
        } else {
            base.get_type_impl(key)
        }
    }

    pub(super) fn insert_table_ref(&mut self, table_name: &TableName) {
        let table_ref = TypeDefinition::table_ref(table_name);
        self.0
            .insert(&table_name.full_name().to_string(), table_ref);
    }

    pub(super) fn insert_create_enum(&mut self, name: &FullName, create_enum: &CreateEnum) {
        self.0.insert(
            &name.to_string(),
            TypeDefinition::from(&create_enum.with_name(name)),
        );
    }

    pub(super) fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &CreateCompositeType,
    ) {
        self.0
            .insert(&name.to_string(), TypeDefinition::from(create_comp_type));
    }

    pub(super) fn insert_create_domain(&mut self, name: &FullName, create_domain: &CreateDomain) {
        self.0
            .insert(&name.to_string(), TypeDefinition::from(create_domain));
    }
}
