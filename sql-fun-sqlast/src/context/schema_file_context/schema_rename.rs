//! Move catalog bindings without changing the SQL that defined the objects.
use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, ConflictInfoRead, ConversionInfoRead, ForeignTableInfoRead,
        IndexInfoRead, ObjectInfoRead, OperatorFamilyInfoRead, OperatorInfoRead, OwnershipInfoRead,
        SequenceInfoRead, TableInfoRead, TextSearchConfigurationInfoRead,
        TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead,
        TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyKind, DependencyRegistration},
        schema_file_context::{SchemaCatalog, SchemaFileContext, layered_map::RekeyError},
    },
    names::{FullName, OperatorName, SchemaName},
    sem::{
        AnalysisError, Kind, OperatorDefinition, OperatorFamilyKey, OperatorIdentity,
        OwnershipIdentity, RenameSchema, TypeDefinition, TypeReference,
    },
};
use std::collections::{HashMap, HashSet};

impl SchemaFileContext {
    pub(super) fn rename_schema(mut self, statement: &RenameSchema) -> Result<Self, AnalysisError> {
        if !statement.is_applicable() {
            return Ok(self);
        }
        let old = statement.original();
        let new = statement.destination();
        let catalog = &self.inner.catalog;
        let Some(id) = catalog.schema_id(old) else {
            return AnalysisError::raise_unexpected_none("bound schema rename");
        };
        let original = FullName::from_local_name(old);
        let destination = FullName::from_local_name(new);
        let old_key = original
            .to_sql(Dialect::postgres())
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        let new_key = destination
            .to_sql(Dialect::postgres())
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        let comment = catalog.schema_comment(old).map(str::to_owned);
        let source = DependencyIdentity::Schema(id);
        let namespace = SchemaName::from(new);
        let members = catalog.registered_dependents(&source).to_vec();
        for member in &members {
            if let DependencyIdentity::Table(id) = member.dependent()
                && let Some((key, _)) = catalog.get_table_by_id(*id)
                && catalog
                    .get_table_impl(&key.replace_schema(&namespace))
                    .is_some()
            {
                return Err(RekeyError::OccupiedDestination.into());
            }
        }
        let catalog = &mut self.inner.catalog;
        catalog.move_schema_types(&source, old, &namespace)?;
        for identity in catalog.registered_schema_routines(old) {
            let destination = identity.with_name(&identity.name().replace_schema(&namespace));
            catalog.move_schema_routine(identity, destination)?;
        }
        for member in members {
            catalog.move_schema_member(member.dependent(), &namespace)?;
        }
        catalog.rename_extension_member(ObjectKind::SCHEMA, &original, &destination);
        catalog.schemas.rekey(&old.to_owned(), &new.to_owned())?;
        catalog.schema_comments.insert(&old_key, None);
        catalog.schema_comments.insert(&new_key, comment);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ConflictInfoRead, ConversionInfoRead, ForeignTableInfoRead,
            IndexInfoRead, ObjectInfoRead, OperatorFamilyInfoRead, OperatorInfoRead,
            OwnershipInfoRead, ParseContext, SchemaFileContext, SequenceInfoRead, TableInfoRead,
            TextSearchConfigurationInfoRead, TextSearchDictionaryInfoRead,
            TextSearchParserInfoRead, TextSearchTemplateInfoRead, TypeInfoRead, ViewInfoRead,
            dependency::DependencyIdentity,
        },
        names::{FullName, OperatorName},
        sem::OperatorFamilyKey,
        test_helpers::schema_creation::{apply, child, postgres},
        test_helpers::{
            heavy::selected_root::selected_root, ownership::ownership_context,
            statements::schema_postgres,
        },
    };

    #[test]
    fn cascade_masks_moved_foreign_table_only_in_child() -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE SCHEMA src;
             CREATE EXTENSION wrappers;
             CREATE FOREIGN DATA WRAPPER wrapper;
             ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE src.ft(i integer) SERVER srv;
             ALTER SCHEMA src RENAME TO dst;",
            ownership_context(),
        )?
        .freeze();
        let current = FullName::with_schema("dst", "ft");
        let id = parent.foreign_table(&current).unwrap().id();
        let removed = schema_postgres("DROP EXTENSION wrappers CASCADE", child(parent.clone()))?;
        assert!(removed.foreign_table_by_id(id).is_none());
        assert!(removed.foreign_table(&current).is_none());
        assert!(removed.object_kind(&current).is_none());
        assert_eq!(parent.foreign_table_binding(id).unwrap().name(), &current);
        assert_eq!(parent.foreign_table(&current).unwrap().id(), id);
        assert!(parent.object_kind(&current).is_some());
        Ok(())
    }

    #[rstest::rstest]
    #[case::table("CREATE TABLE src.ft(i integer)")]
    #[case::view("CREATE VIEW src.ft AS SELECT 1 AS i")]
    fn vacated_foreign_table_name_accepts_other_relations(
        #[case] replacement: &str,
    ) -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE SCHEMA src;
             CREATE FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE src.ft(i integer) SERVER srv;",
            ownership_context(),
        )?
        .freeze();
        let old = FullName::with_schema("src", "ft");
        let current = FullName::with_schema("dst", "ft");
        let id = parent.foreign_table(&old).unwrap().id();
        let moved = apply(
            child(parent),
            "ALTER SCHEMA src RENAME TO dst; CREATE SCHEMA src;",
        )?;
        let reused = schema_postgres(replacement, moved)?;

        for key in [&old, &current] {
            assert!(reused.object_kind(key).is_some(), "{key}");
        }
        assert!(reused.foreign_table(&old).is_none());
        assert_eq!(reused.foreign_table(&current).unwrap().id(), id);
        assert_eq!(reused.foreign_table_binding(id).unwrap().name(), &current);
        assert_eq!(reused.foreign_table_by_id(id).unwrap().name(), &old);
        Ok(())
    }

    #[test]
    fn enumeration_follows_schema_bindings_across_layers() -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE SCHEMA src;
             CREATE FOREIGN DATA WRAPPER wrapper;
             CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
             CREATE FOREIGN TABLE src.ft(i integer) SERVER srv;
             CREATE SEQUENCE src.seq;
             CREATE TABLE src.t(i integer);
             CREATE INDEX ix ON src.t(i);",
            ownership_context(),
        )?
        .freeze();
        let old_ft = FullName::with_schema("src", "ft");
        let old_seq = FullName::with_schema("src", "seq");
        let ft = FullName::with_schema("dst", "ft");
        let seq = FullName::with_schema("dst", "seq");
        let foreign = parent.foreign_table(&old_ft).unwrap().id();
        let sequence = parent.get_sequence_impl(&old_seq).unwrap().id();
        let table = parent
            .get_table_impl(&FullName::with_schema("src", "t"))
            .unwrap()
            .id();
        let index = parent
            .get_index_impl(&FullName::with_schema("src", "ix"))
            .unwrap()
            .id();
        let dependent = DependencyIdentity::foreign_table(foreign);
        let server = DependencyIdentity::foreign_server("srv");
        let assert_moved = |context: &SchemaFileContext| {
            assert!(context.problems().is_empty(), "{:?}", context.problems());
            let binding = context.foreign_table_binding(foreign).unwrap();
            assert_eq!(binding.name(), &ft);
            assert_eq!(binding.definition().name(), &old_ft);
            assert_eq!(context.foreign_table(&ft).unwrap().id(), foreign);
            assert!(context.dependency_targets(&dependent).contains(&server));
            let (name, definition) = context.get_sequence_by_id(sequence).unwrap();
            assert_eq!(name, &seq);
            assert_eq!(definition.name(), &old_seq);
            assert_eq!(context.get_sequence_impl(&seq).unwrap().id(), sequence);

            assert!(context.object_kind(&ft).is_some());

            let indexes = context.indexes_for_table_id(table);
            assert_eq!(indexes.len(), 1);
            assert_eq!(indexes[0].id(), index);
            assert_eq!(
                context.index_name_by_id(index),
                Some(&FullName::with_schema("dst", "ix"))
            );
        };
        let moved = apply(child(parent.clone()), "ALTER SCHEMA src RENAME TO dst")?;
        assert_moved(&moved);
        assert!(moved.object_kind(&old_ft).is_none());
        assert!(moved.get_sequence_impl(&old_seq).is_none());
        let inherited = child(moved.freeze());
        assert_moved(&inherited);
        assert!(inherited.foreign_table(&old_ft).is_none());
        assert!(inherited.get_sequence_impl(&old_seq).is_none());
        let reused = apply(
            inherited,
            "CREATE SCHEMA src; CREATE SEQUENCE src.seq;
             CREATE FOREIGN TABLE src.ft(i integer) SERVER srv;",
        )?;
        assert_moved(&reused);
        assert_ne!(reused.foreign_table(&old_ft).unwrap().id(), foreign);
        assert_ne!(reused.get_sequence_impl(&old_seq).unwrap().id(), sequence);
        assert!(reused.object_kind(&old_ft).is_some());
        assert_eq!(reused.get_sequence_by_id(sequence).unwrap().0, &seq);
        assert_eq!(
            parent.foreign_table_binding(foreign).unwrap().name(),
            &old_ft
        );
        assert_eq!(parent.get_sequence_by_id(sequence).unwrap().0, &old_seq);
        assert!(parent.dependency_targets(&dependent).contains(&server));
        Ok(())
    }

    #[test]
    fn schema_rename_preserves_inherited_bindings() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA src;
             COMMENT ON SCHEMA src IS 'original';
             CREATE TABLE src.t(i integer);
             CREATE INDEX idx ON src.t(i);
             CREATE SEQUENCE src.seq;
             CREATE VIEW src.v AS SELECT i FROM src.t;",
        )?
        .freeze();
        let old = FullName::with_schema("src", "t");
        let new = FullName::with_schema("dst", "t");
        let table = parent.get_table_impl(&old).unwrap().id();
        let sequence = parent
            .get_sequence_impl(&FullName::with_schema("src", "seq"))
            .unwrap()
            .id();
        let index = parent
            .get_index_impl(&FullName::with_schema("src", "idx"))
            .unwrap()
            .id();
        let view = parent
            .get_view_impl(&FullName::with_schema("src", "v"))
            .unwrap()
            .id();
        let context = apply(
            child(parent.clone()),
            "ALTER SCHEMA src RENAME TO dst; CREATE SCHEMA src;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.get_table_impl(&old).is_none());
        assert_eq!(context.get_table_by_id(table).unwrap().0, &new);
        assert_eq!(
            context.get_view_by_id(view).unwrap().0,
            &FullName::with_schema("dst", "v")
        );
        assert_eq!(
            context.get_sequence_by_id(sequence).unwrap().0,
            &FullName::with_schema("dst", "seq")
        );
        assert_eq!(
            context
                .get_index_impl(&FullName::with_schema("dst", "idx"))
                .unwrap()
                .id(),
            index
        );
        for local in ["t", "v"] {
            let old = FullName::with_schema("src", local);
            let new = FullName::with_schema("dst", local);
            let id = parent.type_id_impl(&old).unwrap();
            assert_eq!(context.type_id_impl(&new), Some(id));
            assert_eq!(context.type_name_impl(id), Some(&new));
            let array = FullName::with_schema("dst", &format!("_{local}"));
            assert_eq!(context.generated_array_name_impl(id), Some(&array));
            assert_eq!(
                context.array_type_by_catalog_name(&array),
                Some(crate::sem::TypeReference::bound(id, true))
            );
            assert!(
                context
                    .array_type_by_catalog_name(parent.generated_array_name_impl(id).unwrap())
                    .is_none()
            );
        }
        assert_eq!(context.schema_comment("dst"), Some("original"));
        assert_eq!(context.schema_comment("src"), None);
        assert!(parent.schema_definition("dst").is_none());
        let rejected = apply(context, "ALTER SCHEMA dst RENAME TO src")?;
        assert_eq!(rejected.get_table_by_id(table).unwrap().0, &new);
        assert_eq!(rejected.problems().len(), 1);
        let removed = apply(rejected, "DROP SCHEMA dst CASCADE")?;
        assert!(removed.get_table_by_id(table).is_none());
        assert!(removed.get_view_by_id(view).is_none());
        Ok(())
    }
    #[test]
    fn repeated_rename_preserves_index_lookup_after_reuse() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA a; CREATE TABLE a.t(i integer); CREATE UNIQUE INDEX ix ON a.t(i);",
        )?
        .freeze();
        let table = parent
            .get_table_impl(&FullName::with_schema("a", "t"))
            .unwrap()
            .id();
        let original = FullName::with_schema("a", "ix");
        let index = parent.get_index_impl(&original).unwrap().id();
        let first=apply(child(parent.clone()),"ALTER SCHEMA a RENAME TO b; CREATE SCHEMA a; CREATE TABLE a.t(i integer); CREATE INDEX ix ON a.t(i);")?.freeze();
        let second = apply(child(first.clone()), "ALTER SCHEMA b RENAME TO c;")?;
        assert!(second.problems().is_empty());
        assert_eq!(parent.index_name_by_id(index), Some(&original));
        assert_eq!(
            first.index_name_by_id(index),
            Some(&FullName::with_schema("b", "ix"))
        );
        assert_eq!(
            second.index_name_by_id(index),
            Some(&FullName::with_schema("c", "ix"))
        );
        assert!(
            second
                .get_index_impl(&FullName::with_schema("b", "ix"))
                .is_none()
        );
        assert_ne!(second.get_index_impl(&original).unwrap().id(), index);
        assert_eq!(
            second
                .indexes_for_table_id(table)
                .iter()
                .map(|item| item.id())
                .collect::<Vec<_>>(),
            [index]
        );
        Ok(())
    }

    #[test]
    fn extension_removes_only_renamed_schema() -> testresult::TestResult {
        let parent = postgres(
            "CREATE EXTENSION bundle; CREATE SCHEMA src; ALTER EXTENSION bundle ADD SCHEMA src;",
        )?
        .freeze();
        let original = parent.schema_id("src").unwrap();
        let renamed = apply(
            child(parent.clone()),
            "ALTER SCHEMA src RENAME TO dst; CREATE SCHEMA src;",
        )?;
        assert_eq!(renamed.schema_id("dst"), Some(original));
        assert_ne!(renamed.schema_id("src"), Some(original));
        assert_eq!(parent.schema_id("src"), Some(original));
        let context = apply(renamed, "DROP EXTENSION bundle CASCADE;")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.schema_definition("src").is_some());
        assert!(context.schema_definition("dst").is_none());
        Ok(())
    }

    #[test]
    fn named_bindings_follow_the_effective_layer() -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE SCHEMA src;
            CREATE TYPE src.record_type AS (i integer);
            CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
            CREATE FOREIGN DATA WRAPPER schema_wrapper;
            CREATE SERVER schema_server FOREIGN DATA WRAPPER schema_wrapper;
            CREATE FOREIGN TABLE src.remote_data (id integer) SERVER schema_server;
            CREATE FUNCTION public.schema_lexize(internal, internal, internal, internal)
              RETURNS internal AS 'dsimple_lexize' LANGUAGE internal;
            CREATE FUNCTION public.schema_start(internal, int4)
              RETURNS internal AS 'prsd_start' LANGUAGE internal;
            CREATE FUNCTION public.schema_token(internal, internal, internal)
              RETURNS internal AS 'prsd_nexttoken' LANGUAGE internal;
            CREATE FUNCTION public.schema_end(internal)
              RETURNS void AS 'prsd_end' LANGUAGE internal;
            CREATE FUNCTION public.schema_types(internal)
              RETURNS internal AS 'prsd_lextype' LANGUAGE internal;
            CREATE TEXT SEARCH TEMPLATE src.simple (LEXIZE = public.schema_lexize);
            CREATE TEXT SEARCH DICTIONARY src.words (TEMPLATE = src.simple);
            CREATE TEXT SEARCH PARSER src.tokens (
              START = public.schema_start, GETTOKEN = public.schema_token,
              END = public.schema_end, LEXTYPES = public.schema_types
            );
            CREATE TEXT SEARCH CONFIGURATION src.config (PARSER = src.tokens);
            CREATE COLLATION src.c (locale = 'C');
            CREATE OPERATOR FAMILY src.fam USING btree;
            CREATE OPERATOR CLASS src.ops FOR TYPE integer USING btree FAMILY src.fam AS OPERATOR 3 =, FUNCTION 1 pg_catalog.btint4cmp(integer,integer);
            CREATE FUNCTION src.f(integer) RETURNS integer LANGUAGE SQL AS 'SELECT $1';
            CREATE PROCEDURE src.p() LANGUAGE SQL AS 'SELECT 1';
            CREATE AGGREGATE src.total(integer) (SFUNC=pg_catalog.int4pl, STYPE=integer, INITCOND='0');
            CREATE OPERATOR src.%% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=pg_catalog.int4pl);
            CREATE FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean) RETURNS integer AS 'callback_fixture' LANGUAGE C;
            CREATE DEFAULT CONVERSION src.conv FOR 'KOI8R' TO 'WIN1251' FROM public.callback;",
            child(selected_root()?),
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let record = parent
            .type_id_impl(&FullName::with_schema("src", "record_type"))
            .unwrap();
        let config = parent
            .text_search_configuration(&FullName::with_schema("src", "config"))
            .unwrap()
            .id();
        let foreign = parent
            .foreign_table(&FullName::with_schema("src", "remote_data"))
            .unwrap()
            .id();
        let first = apply(
            child(parent.freeze()),
            "ALTER SCHEMA src RENAME TO middle; CREATE SCHEMA src;",
        )?;
        let context = apply(child(first.freeze()), "ALTER SCHEMA middle RENAME TO dst;")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        for (schema, visible) in [("src", false), ("middle", false), ("dst", true)] {
            let name = |local: &str| FullName::with_schema(schema, local);
            assert_eq!(
                context.type_id_impl(&name("record_type")),
                if visible { Some(record) } else { None }
            );
            assert_eq!(context.object_kind(&name("record_type")).is_some(), visible);
            assert_eq!(
                context
                    .foreign_table(&name("remote_data"))
                    .map(|table| table.id()),
                if visible { Some(foreign) } else { None }
            );
            assert_eq!(
                context
                    .text_search_configuration(&name("config"))
                    .map(|entry| entry.id()),
                if visible { Some(config) } else { None }
            );
            assert_eq!(
                context.text_search_parser(&name("tokens")).is_some(),
                visible
            );
            assert_eq!(
                context.text_search_template(&name("simple")).is_some(),
                visible
            );
            assert_eq!(
                context.text_search_dictionary(&name("words")).is_some(),
                visible
            );
            assert_eq!(context.collation_definition(&name("c")).is_some(), visible);
            assert_eq!(context.conversion(&name("conv")).is_some(), visible);
            assert_eq!(
                context
                    .operator_class_definition(&name("ops"), "btree")
                    .is_some(),
                visible
            );
            assert_eq!(
                context
                    .operator_family(&OperatorFamilyKey::new(name("fam"), "btree"))
                    .is_some(),
                visible
            );
            assert_eq!(
                context
                    .get_operator_op(&OperatorName::from_full_name(&name("%%")), true, true)
                    .is_some(),
                visible
            );
            for routine in ["p", "total", "f"] {
                assert_eq!(
                    !context.routine_definitions(&name(routine)).is_empty(),
                    visible,
                    "{schema}.{routine}"
                );
            }
        }
        Ok(())
    }
}

impl SchemaCatalog {
    fn move_schema_types(
        &mut self,
        source: &DependencyIdentity,
        old: &str,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        // Named types depend directly on the schema. Row types depend on their relation.
        let mut types = HashSet::new();
        for edge in self.registered_dependents(source) {
            match edge.dependent() {
                DependencyIdentity::Type(TypeReference::Bound(reference)) => {
                    types.insert(reference.id());
                }
                owner @ (DependencyIdentity::Table(_)
                | DependencyIdentity::View(_)
                | DependencyIdentity::ForeignTable(_)) => {
                    for row in self.registered_dependents(owner) {
                        if let DependencyIdentity::Type(TypeReference::Bound(reference)) =
                            row.dependent()
                            && !reference.is_array()
                        {
                            types.insert(reference.id());
                        }
                    }
                }
                _ => {}
            }
        }
        for id in types {
            let Some((name, definition)) = self.type_declaration_impl(id) else {
                continue;
            };
            if name.schema().is_none_or(|schema| schema.as_str() != old) {
                continue;
            }
            let kind = if matches!(definition, TypeDefinition::Domain(_)) {
                ObjectKind::DOMAIN
            } else {
                ObjectKind::TYPE
            };
            let name = name.clone();
            let replacement = name.replace_schema(namespace);
            if self.object_kind(&name) == Some(Kind::composite_type()) {
                self.move_schema_entry(&name, &replacement)?;
            }
            self.types.rekey(&name, &replacement)?;
            self.rename_generated_array(&replacement);
            self.rename_extension_member(kind, &name, &replacement);
        }
        Ok(())
    }

    fn move_schema_member(
        &mut self,
        member: &DependencyIdentity,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        use DependencyIdentity as D;
        let key = match member {
            D::TextSearchConfiguration(id) => {
                if let Some(key) = self.text_search_configuration_key(*id).cloned() {
                    self.move_named_bindings(&key, &key.replace_schema(namespace));
                }
                return Ok(());
            }
            D::Table(id) => self.get_table_by_id(*id).map(|(name, _)| name.clone()),
            D::View(id) => self.get_view_by_id(*id).map(|(name, _)| name.clone()),
            D::Sequence(id) => self.get_sequence_by_id(*id).map(|(name, _)| name.clone()),
            D::ForeignTable(id) => self
                .foreign_table_binding(*id)
                .map(|binding| binding.name().clone()),
            D::OperatorClass(name, method) => {
                self.move_access_method_keys(name, &name.replace_schema(namespace), method);
                return self.move_named_edges(member, name, namespace);
            }
            D::OperatorFamily(key) => {
                self.move_access_method_keys(
                    key.name(),
                    &key.name().replace_schema(namespace),
                    key.method(),
                );
                return self.move_named_edges(member, key.name(), namespace);
            }
            D::Operator(identity) => {
                if let Some(name) = identity.name().full_name() {
                    self.move_operator_bindings(&name, &name.replace_schema(namespace));
                    self.move_named_edges(member, &name, namespace)?;
                }
                return Ok(());
            }
            D::Conversion(name)
            | D::Collation(name)
            | D::TextSearchParser(name)
            | D::TextSearchDictionary(name)
            | D::TextSearchTemplate(name) => {
                self.move_named_bindings(name, &name.replace_schema(namespace));
                return self.move_named_edges(member, name, namespace);
            }
            _ => return Ok(()),
        };
        if let Some(name) = key {
            let indexes = self
                .indexes_for_relation(&name)
                .into_iter()
                .map(|index| index.id())
                .collect::<Vec<_>>();
            for id in indexes {
                if let Some(key) = self.index_name_by_id(id).cloned() {
                    self.relocate_index(&key, &key.replace_schema(namespace))?;
                }
            }
            self.move_schema_entry(&name, &name.replace_schema(namespace))?;
        }
        Ok(())
    }

    fn move_named_edges(
        &mut self,
        member: &DependencyIdentity,
        name: &FullName,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        use crate::context::schema_file_context::{
            conversion_info::DependentConversion,
            dependency::{
                DependentCollation, DependentOperator, DependentOperatorClass,
                DependentOperatorFamily,
            },
            text_search_dictionary_info::DependentTextSearchDictionary,
            text_search_parser_info::DependentTextSearchParser,
            text_search_template_info::DependentTextSearchTemplate,
        };
        use DependencyIdentity as D;
        let new = name.replace_schema(namespace);
        let registration = |kind| match member {
            D::Conversion(_) => DependentConversion::registration(&new, kind),
            D::Collation(_) => DependentCollation::registration(&new, kind),
            D::TextSearchDictionary(_) => DependentTextSearchDictionary::registration(&new, kind),
            D::TextSearchParser(_) => DependentTextSearchParser::registration(&new, kind),
            D::TextSearchTemplate(_) => DependentTextSearchTemplate::registration(&new, kind),
            D::OperatorFamily(key) => DependentOperatorFamily::registration(
                &OperatorFamilyKey::new(new.clone(), key.method()),
                kind,
            ),
            D::OperatorClass(_, method) => DependentOperatorClass::registration(&new, method, kind),
            D::Operator(identity) => {
                let operands = identity.operands();
                let renamed = std::sync::Arc::new(OperatorIdentity::from_signature(
                    OperatorName::from_full_name(&new),
                    operands.left().cloned(),
                    operands.right().clone(),
                ));
                DependencyRegistration::new(
                    D::Operator(renamed.clone()),
                    kind,
                    std::sync::Arc::new(DependentOperator::new(renamed)),
                )
            }
            _ => unreachable!("name-based schema member"),
        };
        self.rekey_dependency_target(member, registration(DependencyKind::Normal).dependent());
        for target in self.dependency_targets(member).to_vec() {
            let Some(edge) = self
                .registered_dependents(&target)
                .iter()
                .find(|edge| edge.dependent() == member)
            else {
                return AnalysisError::raise_unexpected_none("schema member registration");
            };
            let replacement = registration(edge.kind());
            self.unregister_dependency(&target, member);
            self.register_dependency(target, replacement);
        }
        Ok(())
    }

    fn move_access_method_keys(&mut self, old: &FullName, new: &FullName, method: &str) {
        if let Some(class) = self.operator_class_definition(old, method).cloned() {
            self.operator_classes
                .retain(|(name, item)| name != old || item.access_method() != method);
            self.removed_operator_classes
                .insert((old.clone(), method.to_owned()));
            self.removed_operator_classes
                .remove(&(new.clone(), method.to_owned()));
            self.operator_classes.push((new.clone(), class));
            let member =
                OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_CLASS, old, method);
            self.move_extension_member(member.clone(), member.with_name(new));
        }
        let key = OperatorFamilyKey::new(old.clone(), method);
        if let Some(family) = self.operator_family(&key).cloned() {
            self.operator_families.insert(key, None);
            self.operator_families
                .insert(OperatorFamilyKey::new(new.clone(), method), Some(family));
            let member =
                OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_FAMILY, old, method);
            self.move_extension_member(member.clone(), member.with_name(new));
        }
    }

    fn move_named_bindings(&mut self, old: &FullName, new: &FullName) {
        if let Some(definition) = self.conversion(old).cloned() {
            self.conversions.move_binding(old, new, definition);
            self.rename_extension_member(ObjectKind::CONVERSION, old, new);
        }

        if let Some(value) = self.collation_definition(old).cloned() {
            move_binding(&mut self.collations.entries, old, new, value);
            self.rename_extension_member(ObjectKind::COLLATION, old, new);
        }
        if let Some(value) = self.text_search_parser(old).cloned() {
            move_binding(&mut self.text_search_parsers, old, new, value);
            self.rename_extension_member(ObjectKind::TEXT_SEARCH_PARSER, old, new);
        }
        if let Some(value) = self.text_search_template(old).cloned() {
            move_binding(&mut self.text_search_templates, old, new, value);
            self.rename_extension_member(ObjectKind::TEXT_SEARCH_TEMPLATE, old, new);
        }
        if let Some(value) = self.text_search_configuration(old).cloned() {
            move_binding(&mut self.text_search_configurations, old, new, value);
            self.rename_extension_member(ObjectKind::TEXT_SEARCH_CONFIGURATION, old, new);
        }
        if let Some(value) = self.text_search_dictionary(old).cloned() {
            move_binding(&mut self.text_search_dictionaries, old, new, value);
            self.rename_extension_member(ObjectKind::TEXT_SEARCH_DICTIONARY, old, new);
        }
    }

    fn move_operator_bindings(&mut self, old: &FullName, new: &FullName) {
        let operator = OperatorName::from_full_name(old);
        let key = operator.to_name_string();
        let destination = OperatorName::from_full_name(new).to_name_string();
        for (left, right) in [(true, true), (true, false), (false, true)] {
            if let Some(definition) = self.get_operator_op(&operator, left, right).cloned() {
                let (map, empty) = if !left {
                    (
                        &mut self.right_unary_operators,
                        OperatorDefinition::right_unary(&[]),
                    )
                } else if !right {
                    (
                        &mut self.left_unary_operators,
                        OperatorDefinition::left_unary(&[]),
                    )
                } else {
                    (&mut self.binary_operators, OperatorDefinition::binary(&[]))
                };
                map.insert(&key, empty);
                map.insert(&destination, definition);
            }
        }
    }

    fn move_schema_entry(&mut self, old: &FullName, new: &FullName) -> Result<(), AnalysisError> {
        let Some(kind) = self.object_kind(old) else {
            return Ok(());
        };
        if kind == Kind::composite_type() {
            self.renamed_relations.insert(old.clone());
            self.renamed_relations.remove(new);
            self.objects.insert(&new.to_string(), kind);
            return Ok(());
        }
        if kind == Kind::index() {
            return self.relocate_index(old, new);
        }
        let object = if self.get_table_impl(old).is_some() {
            self.rekey_table(old, new)?;
            ObjectKind::TABLE
        } else if let Some(view) = self.get_view_impl(old).cloned() {
            self.rekey_view(old, new)?;
            if view.is_materialized() {
                ObjectKind::MATERIALIZED_VIEW
            } else {
                ObjectKind::VIEW
            }
        } else if self.get_sequence_impl(old).is_some() {
            self.sequences.rekey(old, new)?;
            ObjectKind::SEQUENCE
        } else if self.foreign_table(old).is_some() {
            self.foreign_tables.rekey(old, new)?;
            ObjectKind::FOREIGN_TABLE
        } else {
            return Ok(());
        };
        self.rename_extension_member(object, old, new);
        self.renamed_relations.insert(old.clone());
        self.renamed_relations.remove(new);
        self.objects.insert(&new.to_string(), kind);
        Ok(())
    }
}

fn move_binding<T>(
    entries: &mut HashMap<FullName, Option<T>>,
    old: &FullName,
    new: &FullName,
    value: T,
) {
    entries.insert(old.clone(), None);
    entries.insert(new.clone(), Some(value));
}
