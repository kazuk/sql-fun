use std::collections::HashMap;

use crate::{
    TrieMap,
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, GetSourcePathWithSpanOpt, TypeId, TypeInfoRead, TypeInfoWrite,
        dependency::DependencyIdentity,
        schema_file_context::{SchemaCatalog, SchemaFileContext, table_rename::RenameUpdates},
    },
    error::AnalysisError,
    names::{FullName, TableName},
    sem::{CreateCompositeType, CreateDomain, CreateEnum, Kind, TypeDefinition, TypeReference},
};

impl TypeInfoRead for SchemaCatalog {
    fn type_id(&self, key: &FullName) -> Option<TypeId> {
        if self.renamed_types.contains(key) {
            return None;
        }
        if let Some(id) = self.types.id(key) {
            Some(id)
        } else {
            self.base.type_id(key)
        }
    }

    fn type_definition_by_id(&self, id: TypeId) -> Option<&TypeDefinition> {
        self.type_name_by_id(id)?;
        if let Some(definition) = self.types.definitions.get(&id) {
            Some(definition)
        } else {
            self.base.type_definition_by_id(id)
        }
    }

    fn type_name_by_id(&self, id: TypeId) -> Option<&FullName> {
        let name = if let Some(name) = self.types.names_by_id.get(&id) {
            name
        } else {
            self.base.type_name_by_id(id)?
        };
        if self.type_id(name) == Some(id) {
            Some(name)
        } else {
            None
        }
    }

    fn local_type_references(&self) -> Vec<TypeReference> {
        self.types
            .defined_type_references()
            .filter(|reference| {
                reference
                    .full_name()
                    .is_none_or(|name| !self.renamed_types.contains(name))
            })
            .collect()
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
        if Dialect::from(self.metadata()) != Dialect::postgres()
            || self.get_type_impl(key).is_some()
        {
            return None;
        }
        let id = self.generated_array_id(key)?;
        let element = self.type_name_by_id(id)?;
        Some(TypeReference::concrete_type_ref(element, true))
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
    fn type_id(&self, key: &FullName) -> Option<TypeId> {
        self.inner.catalog.type_id(key)
    }

    fn type_definition_by_id(&self, id: TypeId) -> Option<&TypeDefinition> {
        self.inner.catalog.type_definition_by_id(id)
    }

    fn type_name_by_id(&self, id: TypeId) -> Option<&FullName> {
        self.inner.catalog.type_name_by_id(id)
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
        let original_id = context.type_id(&names[0]).expect("original row type ID");
        for name in &names {
            assert!(layer.type_creation_location(name).is_none());
        }
        assert!(layer.type_definition_by_id(original_id).is_none());
        let layer = apply_located_ownership_sql(layer, &source, recreate)?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());
        let recreated_id = layer.type_id(&names[0]).expect("recreated row type ID");
        assert_ne!(original_id, recreated_id);
        assert!(layer.type_definition_by_id(original_id).is_none());
        assert!(context.type_definition_by_id(original_id).is_some());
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
        self.inner.catalog.renamed_relations.remove(name);
        self.inner.catalog.renamed_types.remove(name);
        let catalog = self.inner.catalog.as_mut();
        let mut definition = create_comp_type.clone();
        definition.bind_field_types(catalog);
        catalog
            .types
            .insert_create_composite_type(name, &definition);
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
        let catalog = self.inner.catalog.as_mut();
        let mut domain = create_domain.clone();
        domain.bind_base(catalog);
        catalog.types.insert_create_domain(name, &domain);
        let dependent = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false));
        self.inner.catalog.clear_dependency_sources(&dependent);
        if let Some(base) = create_domain.base_type() {
            self.inner.catalog.register_type_reference(&dependent, base);
        }
        self.inner.catalog.register_array_dependency(name, false);
        self.record_named_extension_member(ObjectKind::DOMAIN, name);
    }

    fn insert_shell_or_base_type(&mut self, name: &FullName, definition: &TypeDefinition) {
        let catalog = &mut self.inner.catalog;
        let id = if definition.is_shell() {
            None
        } else {
            catalog.type_id(name)
        };
        let mut retained = definition.clone();
        retained.bind_base_element(catalog.as_ref());
        catalog.renamed_types.remove(name);
        catalog.types.insert(name, id, retained);
        if definition.is_shell() {
            catalog.move_conflicting_array_name(name);
            self.record_named_extension_member(ObjectKind::TYPE, name);
        } else if definition.has_postgres_array_type() {
            self.inner.catalog.register_array_dependency(name, false);
        }
    }

    fn rename_type(&mut self, old: &FullName, new: &FullName) -> Result<(), AnalysisError> {
        let Some(mut definition) = self.get_type_impl(old).cloned() else {
            return AnalysisError::raise_unexpected_none("validated type rename");
        };
        let is_composite = definition.is_composite_type();
        let kind = if matches!(definition, TypeDefinition::Domain(_)) {
            ObjectKind::DOMAIN
        } else {
            ObjectKind::TYPE
        };
        let original = TableName::from(old.clone());
        let destination = TableName::from(new.clone());
        let updates = RenameUpdates::prepare_type(self, &original, &destination)?;
        definition.rename_relation(&original, &destination);
        definition.extend_applied_alter_locations(
            self.get_source_path_with_span()
                .map_or(&[], std::slice::from_ref),
        );
        let catalog = &mut self.inner.catalog;
        let id = catalog.type_id(old);
        catalog.retire_local_array_name(id);
        catalog.renamed_types.insert(old.clone());
        catalog.renamed_types.remove(new);
        catalog.types.clear_name(old);
        catalog.types.insert(new, id, definition.clone());
        if definition.has_postgres_array_type() {
            catalog.register_generated_array_name(new);
        } else {
            catalog.move_conflicting_array_name(new);
        }
        if is_composite {
            catalog.renamed_relations.insert(old.clone());
            catalog.renamed_relations.remove(new);
            catalog
                .objects
                .insert(&new.to_string(), Kind::composite_type());
        }
        catalog.rename_extension_member(kind, old, new);
        catalog.rename_declared_type_dependencies(old, new, &definition);
        updates.commit(catalog, &destination);
        Ok(())
    }

    fn replace_type_settings(&mut self, name: &FullName, definition: &TypeDefinition) {
        self.inner.catalog.replace_type_definition(name, definition);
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
mod type_rename_tests {
    use crate::{
        context::{
            BaseParseContext, ParseContext, TableInfoRead, TypeInfoRead,
            dependency::DependencyIdentity,
        },
        names::FullName,
        sem::{SemAst, TypeDefinition, TypeReference},
        test_helpers::{ownership::apply_ownership_sql, schema_creation, table_rename},
    };

    #[test]
    fn operator_links_follow_their_bound_operand_types() -> testresult::TestResult {
        use crate::{context::OperatorInfoRead, names::OperatorName, sem::OperatorIdentity};

        let parent = schema_creation::postgres(
            "CREATE TYPE public.mood AS ENUM ('ready');
             CREATE FUNCTION public.matches_mood(public.mood, public.mood) RETURNS integer
               LANGUAGE sql AS 'SELECT 1';
             CREATE OPERATOR public.%% (LEFTARG = public.mood, RIGHTARG = public.mood,
               FUNCTION = public.matches_mood, COMMUTATOR = OPERATOR(public.%%));",
        )?
        .freeze();
        let child = schema_creation::child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('new')")?.into_context();
        let operator = |local| {
            let name = FullName::with_schema("public", local);
            let operand = TypeReference::from_full_name(name);
            OperatorIdentity::bound(
                &OperatorName::from_parts(Some("public"), "%%"),
                Some(&operand),
                &operand,
            )
        };
        let original = operator("mood");
        let renamed = operator("state");
        assert_eq!(
            parent.operator_links(&original).unwrap().target(true),
            Some(&original)
        );
        assert_eq!(
            child.operator_links(&renamed).unwrap().target(true),
            Some(&renamed)
        );
        assert!(child.operator_links(&original).is_none());
        Ok(())
    }

    #[test]
    fn retained_routine_signature_projects_types_for_the_effective_catalog()
    -> testresult::TestResult {
        use crate::{context::OwnershipInfoRead, sem::OverloadVariant};

        let parent = schema_creation::postgres(
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE FUNCTION public.identity(public.mood) RETURNS public.mood
               LANGUAGE sql AS 'SELECT $1';",
        )?
        .freeze();
        let child = schema_creation::child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('new')")?.into_context();

        let routine = FullName::with_schema("public", "identity");
        let mut declaration = parent.routine_definitions(&routine).remove(0);
        let original = TypeReference::from_full_name(FullName::with_schema("public", "mood"));
        let renamed = TypeReference::from_full_name(FullName::with_schema("public", "state"));
        for reference in [&original, &renamed, &original] {
            if reference == &renamed {
                declaration.project_catalog_types(&child);
            } else {
                declaration.project_catalog_types(&parent);
            }
            let signature = declaration
                .overloads()
                .get_at(0)
                .expect("declared signature");
            assert_eq!(signature.ret_type().as_ref(), Some(reference));
            assert_eq!(signature.params()[0].get_type(), Some(reference));
            let serialized = ::serde_json::to_value(signature)?;
            assert_eq!(serialized["ret_type"], ::serde_json::to_value(reference)?);
            let restored: OverloadVariant = ::serde_json::from_value(serialized.clone())?;
            assert_eq!(::serde_json::to_value(restored)?, serialized);
        }
        Ok(())
    }

    #[test]
    fn generated_array_catalog_names_follow_their_declarations() -> testresult::TestResult {
        let parent = schema_creation::postgres(
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE TYPE public._state AS ENUM ('occupied');",
        )?
        .freeze();
        let child = schema_creation::child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('new')")?.into_context();

        let name = |local| FullName::with_schema("public", local);
        let array = |local| TypeReference::concrete_type_ref(&name(local), true);
        let state_array = if child
            .postgres_version()
            .is_some_and(|version| version.major() <= 15)
        {
            "___state"
        } else {
            "_state_1"
        };
        assert_eq!(
            child.array_type_by_catalog_name(&name(state_array)),
            Some(array("state"))
        );
        assert_eq!(
            child.array_type_by_catalog_name(&name("__state")),
            Some(array("_state"))
        );
        assert!(child.array_type_by_catalog_name(&name("_state")).is_none());
        assert_eq!(
            child.array_type_by_catalog_name(&name("_mood")),
            Some(array("mood"))
        );
        assert!(
            parent
                .array_type_by_catalog_name(&name(state_array))
                .is_none()
        );

        let moved = apply_ownership_sql(child, "CREATE TYPE public._mood AS ENUM ('explicit')")?
            .into_context();
        assert!(moved.array_type_by_catalog_name(&name("_mood")).is_none());
        assert_eq!(
            moved.array_type_by_catalog_name(&name("__mood")),
            Some(array("mood"))
        );
        assert_eq!(
            parent.array_type_by_catalog_name(&name("_mood")),
            Some(array("mood"))
        );
        Ok(())
    }

    #[test]
    fn retained_row_fields_follow_type_identity_in_the_effective_layer() -> testresult::TestResult {
        let parent = schema_creation::postgres(
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE TYPE public.composite AS (value public.mood);
             CREATE TABLE public.items (value public.mood);
             CREATE VIEW public.projected AS SELECT value FROM public.items;",
        )?
        .freeze();
        let child = schema_creation::child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('new')")?.into_context();

        let table = parent
            .get_table_impl(&FullName::with_schema("public", "items"))
            .expect("declared table");
        let column = table.get_column_at(0).expect("declared column");
        let renamed = TypeReference::from_full_name(FullName::with_schema("public", "state"));
        let original = TypeReference::from_full_name(FullName::with_schema("public", "mood"));
        assert_eq!(column.effective_type(&child), Some(renamed.clone()));
        assert_eq!(column.effective_type(&parent), Some(original.clone()));
        for relation in ["composite", "projected"] {
            let definition = parent
                .get_type_impl(&FullName::with_schema("public", relation))
                .expect("declared row type");
            for (columns, expected) in [
                (definition.row_columns(&child), &renamed),
                (definition.row_columns(&parent), &original),
            ] {
                let columns = columns.expect("row columns");
                assert_eq!(columns.get_at(0).unwrap().get_type(), Some(expected));
            }
        }
        Ok(())
    }

    #[test]
    fn retained_domain_base_resolves_through_effective_catalog() -> testresult::TestResult {
        let parent = schema_creation::postgres(
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE DOMAIN public.feeling AS public.mood;",
        )?
        .freeze();
        let child = schema_creation::child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('other')")?.into_context();

        let name = FullName::with_schema("public", "feeling");
        let retained = parent.get_type_impl(&name).expect("declared domain");
        let current = retained.effective_domain_base(&child).expect("bound base");
        let old = retained
            .effective_domain_base(&parent)
            .expect("original base");
        assert_eq!(
            current.full_name(),
            Some(&FullName::with_schema("public", "state"))
        );
        assert_eq!(
            old.full_name(),
            Some(&FullName::with_schema("public", "mood"))
        );

        let independent = schema_creation::postgres("CREATE TYPE public.mood AS ENUM ('other');")?;
        assert!(retained.effective_domain_base(&independent).is_none());
        Ok(())
    }

    #[test]
    fn declaration_id_survives_copy_up_and_old_name_reuse() -> testresult::TestResult {
        let original = schema_creation::postgres("CREATE TYPE public.mood AS ENUM ('ok');")?;
        let old = FullName::with_schema("public", "mood");
        let new = FullName::with_schema("public", "state");
        let id = original.type_id(&old).expect("declared type ID");
        let parent = original.freeze();
        let child = schema_creation::child(parent.clone());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.mood RENAME TO state")?.into_context();
        assert_eq!(child.type_id(&old), None);
        assert_eq!(child.type_id(&new), Some(id));

        let child =
            apply_ownership_sql(child, "CREATE TYPE public.mood AS ENUM ('other')")?.into_context();
        let replacement_id = child.type_id(&old).expect("replacement type ID");
        assert_ne!(replacement_id, id);
        assert_eq!(child.type_id(&new), Some(id));
        assert_eq!(parent.type_id(&old), Some(id));
        assert_eq!(parent.type_id(&new), None);
        assert_eq!(
            child.type_definition_by_id(id).unwrap().full_name(),
            Some(&new)
        );
        assert_eq!(
            parent.type_definition_by_id(id).unwrap().full_name(),
            Some(&old)
        );
        assert!(parent.type_definition_by_id(replacement_id).is_none());
        let child =
            apply_ownership_sql(child, "ALTER TYPE public.state ADD VALUE 'child'")?.into_context();
        assert_eq!(child.type_id(&new), Some(id));
        assert!(
            child
                .type_definition_by_id(id)
                .unwrap()
                .has_enum_label("child")
        );
        assert!(
            !parent
                .type_definition_by_id(id)
                .unwrap()
                .has_enum_label("child")
        );
        Ok(())
    }

    #[test]
    fn rejected_rename_preserves_catalog_and_history() -> testresult::TestResult {
        let original = schema_creation::postgres(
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
        let child = schema_creation::child(original.clone());
        let result = apply_ownership_sql(child, "ALTER TYPE public.state RENAME TO target")?;
        assert!(matches!(result.ast(), SemAst::RenameType(rename)
            if rename.rejection() == Some("type rename destination already exists")));
        let child = result.into_context();
        assert_eq!(child.problems().len(), 1);
        for key in [&name, &destination] {
            let unchanged = original.get_type_impl(key).unwrap();
            let current = child.get_type_impl(key).unwrap();
            assert_eq!(current, unchanged);
            let locations = |definition: &TypeDefinition| {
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
        let context = table_rename::table_layer(true)?;
        let context =
            apply_ownership_sql(context, "CREATE TYPE public.label AS ENUM ('ok')")?.into_context();
        let context = apply_ownership_sql(context, "CREATE TYPE public.custom")?.into_context();
        let context = apply_ownership_sql(context,
            "CREATE TYPE public.custom (INPUT = custom_in, OUTPUT = custom_out, SUBSCRIPT = pg_catalog.jsonb_subscript_handler, ELEMENT = public.label[])",
        )?.into_context();
        let parent = context.freeze();
        let context = schema_creation::child(parent.clone());
        let context = apply_ownership_sql(context, "ALTER TYPE public.label RENAME TO renamed")?
            .into_context();
        let context = apply_ownership_sql(context, "CREATE TYPE public.label AS ENUM ('other')")?
            .into_context();
        let definition = context
            .get_type_impl(&FullName::with_schema("public", "custom"))
            .unwrap();
        let expected =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "renamed"), true);
        assert_eq!(
            definition.base_type_options().unwrap().element(),
            Some(Some(&expected))
        );
        let retained = parent
            .get_type_impl(&FullName::with_schema("public", "custom"))
            .unwrap()
            .base_type_options()
            .unwrap();
        assert_eq!(retained.effective_element(&context), Some(Some(expected)));
        Ok(())
    }

    #[test]
    fn old_name_reuse_preserves_bound_references_and_dependencies() -> testresult::TestResult {
        let context = schema_creation::postgres(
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
            let dependent = DependencyIdentity::Column(table.clone(), column.into());
            let renamed = DependencyIdentity::Type(TypeReference::concrete_type_ref(&new, array));
            let previous = DependencyIdentity::Type(TypeReference::concrete_type_ref(&old, array));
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
        let scalar = DependencyIdentity::Type(TypeReference::concrete_type_ref(&new, false));
        let array = DependencyIdentity::Type(TypeReference::concrete_type_ref(&new, true));
        assert!(
            context
                .direct_dependencies(&array)
                .iter()
                .any(|edge| edge.target() == &scalar)
        );
        let domain = DependencyIdentity::Type(TypeReference::concrete_type_ref(&domain, false));
        assert!(
            context
                .direct_dependencies(&domain)
                .iter()
                .any(|edge| edge.target() == &scalar)
        );
        assert_eq!(
            context.array_type_by_catalog_name(&FullName::with_schema("public", "_state")),
            Some(TypeReference::concrete_type_ref(&new, true))
        );
        Ok(())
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
pub(super) struct TypeDefinitionCollection {
    names: TrieMap<Option<TypeId>>,
    definitions: HashMap<TypeId, TypeDefinition>,
    names_by_id: HashMap<TypeId, FullName>,
    array_names: HashMap<FullName, Option<TypeId>>,
    array_names_by_id: HashMap<TypeId, FullName>,
}

impl SchemaCatalog {
    fn generated_array_id(&self, key: &FullName) -> Option<TypeId> {
        if let Some(binding) = self.types.array_names.get(key) {
            let id = (*binding)?;
            let name = self.type_name_by_id(id)?;
            return if self.type_id(name) == Some(id) {
                Some(id)
            } else {
                None
            };
        }
        let reference = self.base.array_type_by_catalog_name(key)?;
        let name = reference.full_name()?;
        let id = self.base.type_id(name)?;
        if self.type_id(name) == Some(id) && !self.types.array_names_by_id.contains_key(&id) {
            Some(id)
        } else {
            None
        }
    }

    fn next_array_name(&self, element: &FullName) -> FullName {
        let old_style = self
            .postgres_version()
            .is_some_and(|version| version.major() <= 15);
        let local = element.name().as_str();
        for attempt in 0usize.. {
            let prefix = if old_style && attempt < 62 {
                "_".repeat(attempt + 1)
            } else {
                "_".to_owned()
            };
            let suffix = if attempt == 0 || old_style && attempt < 62 {
                String::new()
            } else {
                format!("_{attempt}")
            };
            let mut end = local.len().min(63 - prefix.len() - suffix.len());
            while !local.is_char_boundary(end) {
                end -= 1;
            }
            let name = format!("{prefix}{}{suffix}", &local[..end]);
            let candidate = match (element.catalog(), element.schema()) {
                (Some(catalog), Some(schema)) => {
                    FullName::with_catalog(catalog.as_str(), schema.as_str(), &name)
                }
                (None, Some(schema)) => FullName::with_schema(schema.as_str(), &name),
                _ => FullName::from_local_name(&name),
            };
            if self.get_type_impl(&candidate).is_none()
                && self.generated_array_id(&candidate).is_none()
            {
                return candidate;
            }
        }
        unreachable!("the array-name candidate sequence is unbounded")
    }

    pub(super) fn move_conflicting_array_name(&mut self, key: &FullName) {
        let Some(id) = self.generated_array_id(key) else {
            return;
        };
        // PostgreSQL uses the occupied array name as the seed when moving it.
        let replacement = self.next_array_name(key);
        self.types.array_names.insert(key.clone(), None);
        self.types.set_array_name(id, replacement);
    }

    pub(super) fn register_generated_array_name(&mut self, element: &FullName) {
        if Dialect::from(self.metadata()) != Dialect::postgres() {
            return;
        }
        self.move_conflicting_array_name(element);
        let Some(id) = self.type_id(element) else {
            return;
        };
        if !self.types.array_names_by_id.contains_key(&id) {
            let name = self.next_array_name(element);
            self.types.set_array_name(id, name);
        }
    }

    fn retire_local_array_name(&mut self, id: Option<TypeId>) {
        if let Some(id) = id
            && let Some(name) = self.types.array_names_by_id.remove(&id)
        {
            self.types.array_names.insert(name, None);
        }
    }

    pub(super) fn replace_type_definition(&mut self, key: &FullName, definition: &TypeDefinition) {
        let id = self.type_id(key);
        self.types.insert(key, id, definition.clone());
    }

    pub(super) fn rename_table_row_type(&mut self, old: &FullName, new: &TableName) {
        let id = self.type_id(old);
        self.retire_local_array_name(id);
        self.renamed_types.insert(old.clone());
        self.renamed_types.remove(new.full_name());
        self.types.clear_name(old);
        self.types
            .insert(new.full_name(), id, TypeDefinition::table_ref(new));
    }
}

impl TypeDefinitionCollection {
    fn set_array_name(&mut self, id: TypeId, name: FullName) {
        self.array_names.insert(name.clone(), Some(id));
        self.array_names_by_id.insert(id, name);
    }

    fn id(&self, key: &FullName) -> Option<TypeId> {
        self.names.get(&key.to_string()).copied().flatten()
    }

    fn clear_name(&mut self, key: &FullName) {
        self.names.insert(&key.to_string(), None);
    }

    fn insert(&mut self, key: &FullName, id: Option<TypeId>, definition: TypeDefinition) {
        let id = id.unwrap_or_else(TypeId::allocate);
        self.names.insert(&key.to_string(), Some(id));
        self.definitions.insert(id, definition);
        self.names_by_id.insert(id, key.clone());
    }

    fn definitions_in_name_order(&self) -> impl Iterator<Item = &TypeDefinition> {
        self.names
            .iter()
            .filter_map(|(_, id)| self.definitions.get(&(*id)?))
    }

    pub(super) fn visit_names(&self, mut visit: impl FnMut(&FullName)) {
        for definition in self.definitions_in_name_order() {
            if let Some(name) = definition.full_name() {
                visit(name);
            }
        }
    }

    fn defined_type_references(&self) -> impl Iterator<Item = TypeReference> + '_ {
        self.definitions_in_name_order().filter_map(|definition| {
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
        if let Some(id) = self.id(key)
            && let Some(v) = self.definitions.get(&id)
        {
            Some(v)
        } else {
            base.get_type_impl(key)
        }
    }

    pub(super) fn insert_table_ref(&mut self, table_name: &TableName) {
        let table_ref = TypeDefinition::table_ref(table_name);
        self.insert(table_name.full_name(), None, table_ref);
    }

    pub(super) fn insert_create_enum(&mut self, name: &FullName, create_enum: &CreateEnum) {
        self.insert(
            name,
            None,
            TypeDefinition::from(&create_enum.with_name(name)),
        );
    }

    pub(super) fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &CreateCompositeType,
    ) {
        self.insert(name, None, TypeDefinition::from(create_comp_type));
    }

    pub(super) fn insert_create_domain(&mut self, name: &FullName, create_domain: &CreateDomain) {
        self.insert(name, None, TypeDefinition::from(create_domain));
    }
}
