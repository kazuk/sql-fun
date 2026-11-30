use crate::{
    TrieMap,
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, TypeInfoRead, TypeInfoWrite,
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
        self.catalog.local_type_references()
    }

    fn type_references(&self) -> Vec<TypeReference> {
        self.catalog.type_references()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.catalog.builtin_type_ordered(name)
    }

    fn get_type_impl(&self, key: &FullName) -> Option<&TypeDefinition> {
        self.catalog.get_type_impl(key)
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        self.catalog.array_type_by_catalog_name(key)
    }

    fn get_array_item_type(&self, type_name: &TypeReference) -> Option<TypeReference> {
        self.catalog.get_array_item_type(type_name)
    }
}

impl TypeInfoWrite for SchemaFileContext {
    fn insert_table_ref_type(&mut self, name: &TableName) {
        self.catalog.renamed_types.remove(name.full_name());
        self.catalog.types.insert_table_ref(name);
    }

    fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &CreateCompositeType,
    ) {
        self.catalog.renamed_types.remove(name);
        self.catalog
            .types
            .insert_create_composite_type(name, create_comp_type);
        self.catalog.view_tombstones.remove(name);
        self.catalog
            .objects
            .insert(&name.to_string(), Kind::composite_type());
        self.record_named_extension_member(ObjectKind::TYPE, name);
    }

    fn insert_create_domain(&mut self, name: &FullName, create_domain: &CreateDomain) {
        self.catalog.renamed_types.remove(name);
        self.catalog.types.insert_create_domain(name, create_domain);
        self.record_named_extension_member(ObjectKind::DOMAIN, name);
    }

    fn insert_shell_or_base_type(&mut self, name: &FullName, definition: &TypeDefinition) {
        self.catalog.renamed_types.remove(name);
        self.catalog.types.replace_definition(name, definition);
        if definition.is_shell() {
            self.record_named_extension_member(ObjectKind::TYPE, name);
        }
    }

    fn replace_type_settings(&mut self, name: &FullName, definition: &TypeDefinition) {
        self.catalog.types.replace_definition(name, definition);
    }

    fn insert_create_enum(&mut self, name: &FullName, create_enum: &CreateEnum) {
        self.catalog.renamed_types.remove(name);
        self.catalog.types.insert_create_enum(name, create_enum);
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
