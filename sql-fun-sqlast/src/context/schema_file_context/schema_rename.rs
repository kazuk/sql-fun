//! Move catalog bindings without changing the SQL that defined the objects.
use crate::context::schema_file_context::{
    conversion_info::DependentConversion,
    dependency::{
        DependentCollation, DependentOperator, DependentOperatorClass, DependentOperatorFamily,
    },
    text_search_dictionary_info::DependentTextSearchDictionary,
    text_search_parser_info::DependentTextSearchParser,
    text_search_template_info::DependentTextSearchTemplate,
};
use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, ConflictInfoRead, ConversionInfoRead, IndexInfoRead,
        OperatorFamilyInfoRead, OperatorInfoRead, OwnershipInfoRead, TableInfoRead,
        TextSearchConfigurationInfoRead, TextSearchDictionaryInfoRead, TextSearchParserInfoRead,
        TextSearchTemplateInfoRead,
        dependency::{DependencyIdentity, DependencyKind, DependencyRegistration},
        schema_file_context::{SchemaCatalog, SchemaFileContext, layered_map::RekeyError},
    },
    names::{FullName, OperatorName, SchemaName},
    sem::{
        AnalysisError, ForeignTableId, IndexId, Kind, OperatorDefinition, OperatorFamilyKey,
        OperatorIdentity, OwnershipIdentity, RenameSchema, SequenceId, TableId,
        TextSearchConfigurationId, TypeDefinition, TypeReference, ViewId,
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
        let Some(id) = statement.schema_id() else {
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
        catalog.move_schema_types(&members, &namespace)?;
        for member in members {
            catalog.move_schema_member(member.dependent(), &namespace)?;
        }
        catalog.rename_extension_member(ObjectKind::SCHEMA, &original, &destination);
        catalog.schemas.rename_schema(id, new)?;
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
        sem::{OperatorDefinition, OperatorFamilyKey},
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
            CREATE OPERATOR src.%% (LEFTARG=bigint, RIGHTARG=bigint, FUNCTION=pg_catalog.int8pl);
            CREATE OPERATOR src.%% (RIGHTARG=integer, FUNCTION=pg_catalog.int4um);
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
            let operator = OperatorName::from_full_name(&name("%%"));
            let binary = context.get_operator_op(&operator, true, true);
            let prefix = context.get_operator_op(&operator, false, true);
            if visible {
                assert!(
                    matches!(binary,Some(OperatorDefinition::Binary(entries)) if entries.len()==2)
                );
                assert!(
                    matches!(prefix,Some(OperatorDefinition::RightUnary(entries)) if entries.len()==1)
                );
            } else {
                assert!(binary.is_none());
                assert!(prefix.is_none());
            }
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
        members: &[DependencyRegistration],
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        // Named types belong directly to the schema. Relation row types
        // are internal dependents of the member relation.
        let mut types = HashSet::new();
        for edge in members {
            let member = edge.dependent();
            if let DependencyIdentity::Type(TypeReference::Bound(reference)) = member {
                types.insert(reference.id());
            } else if matches!(
                member,
                DependencyIdentity::Table(_)
                    | DependencyIdentity::View(_)
                    | DependencyIdentity::ForeignTable(_)
            ) {
                for row in self.registered_dependents(member) {
                    if row.kind() == DependencyKind::Internal
                        && let DependencyIdentity::Type(TypeReference::Bound(reference)) =
                            row.dependent()
                        && !reference.is_array()
                    {
                        types.insert(reference.id());
                    }
                }
            }
        }
        for id in types {
            let (name, replacement, entry) = self.types.move_to_schema(id, namespace)?;
            let kind = if matches!(entry.definition(), TypeDefinition::Domain(_)) {
                ObjectKind::DOMAIN
            } else {
                ObjectKind::TYPE
            };
            if matches!(entry.definition(), TypeDefinition::CompositeType(_)) {
                self.publish_moved_name(&name, &replacement, Kind::CompositeType);
            }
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
        match member {
            D::Table(id) => self.move_table(*id, namespace),
            D::View(id) => self.move_view(*id, namespace),
            D::Sequence(id) => self.move_sequence(*id, namespace),
            D::ForeignTable(id) => self.move_foreign_table(*id, namespace),
            D::Routine(identity) => self.move_routine(identity, namespace),
            D::TextSearchConfiguration(id) => self.move_configuration(*id, namespace),
            D::OperatorClass(name, method) => self.move_class(name, method, namespace),
            D::OperatorFamily(key) => self.move_family(key, namespace),
            D::Operator(identity) => self.move_operator(identity, namespace),
            D::Conversion(name) => self.move_conversion(name, namespace),
            D::Collation(name) => self.move_collation(name, namespace),
            D::TextSearchParser(name) => self.move_parser(name, namespace),
            D::TextSearchTemplate(name) => self.move_template(name, namespace),
            D::TextSearchDictionary(name) => self.move_dictionary(name, namespace),
            _ => Ok(()),
        }
    }

    fn move_routine(
        &mut self,
        identity: &std::sync::Arc<OwnershipIdentity>,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let destination = identity.with_name(&identity.name().replace_schema(namespace));
        self.move_schema_routine(identity.clone(), destination)
    }

    fn move_indexes(
        &mut self,
        ids: Vec<IndexId>,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        for id in ids {
            let (old, new, index) = self.indexes.move_to_schema(id, namespace)?;
            let unnamed = index.is_unnamed_key();
            self.renamed_relations.insert(old);
            self.publish_index_name(&new, unnamed);
        }
        Ok(())
    }

    fn move_table(&mut self, id: TableId, namespace: &SchemaName) -> Result<(), AnalysisError> {
        let indexes = self
            .indexes_for_table_id(id)
            .into_iter()
            .map(|index| index.id())
            .collect();
        self.move_indexes(indexes, namespace)?;
        let (old, new) = self.tables.move_to_schema(id, namespace)?;
        self.publish_moved_name(&old, &new, Kind::Table);
        self.rename_extension_member(ObjectKind::TABLE, &old, &new);
        Ok(())
    }

    fn move_view(&mut self, id: ViewId, namespace: &SchemaName) -> Result<(), AnalysisError> {
        let indexes = self
            .indexes_for_view(id)
            .into_iter()
            .map(|index| index.id())
            .collect();
        self.move_indexes(indexes, namespace)?;
        let (old, new, view) = self.views.move_to_schema(id, namespace)?;
        let (kind, object) = if let Some(materialized) = view.materialized_definition() {
            self.materialized_spaces.shift_remove(&old);
            self.materialized_spaces
                .insert(new.clone(), materialized.tablespace().map(str::to_owned));
            (Kind::MaterializedView, ObjectKind::MATERIALIZED_VIEW)
        } else {
            (Kind::View, ObjectKind::VIEW)
        };
        self.publish_moved_name(&old, &new, kind);
        self.rename_extension_member(object, &old, &new);
        Ok(())
    }

    fn move_sequence(
        &mut self,
        id: SequenceId,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let (old, new, _) = self.sequences.move_to_schema(id, namespace)?;
        self.publish_moved_name(&old, &new, Kind::Sequence);
        self.rename_extension_member(ObjectKind::SEQUENCE, &old, &new);
        Ok(())
    }

    fn move_foreign_table(
        &mut self,
        id: ForeignTableId,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let (old, new, _) = self.foreign_tables.move_to_schema(id, namespace)?;
        self.publish_moved_name(&old, &new, Kind::ForeignTable);
        self.rename_extension_member(ObjectKind::FOREIGN_TABLE, &old, &new);
        Ok(())
    }

    fn publish_moved_name(&mut self, old: &FullName, new: &FullName, kind: Kind) {
        self.renamed_relations.insert(old.clone());
        self.renamed_relations.remove(new);
        self.objects.insert(&new.to_string(), kind);
    }

    fn move_named_edges(
        &mut self,
        member: &DependencyIdentity,
        registration: impl Fn(DependencyKind) -> DependencyRegistration,
    ) -> Result<(), AnalysisError> {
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

    fn move_class(
        &mut self,
        old: &FullName,
        method: &str,
        ns: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let new = old.replace_schema(ns);
        let class = self
            .operator_class_definition(old, method)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        self.operator_classes
            .retain(|(name, item)| name != old || item.access_method() != method);
        self.removed_operator_classes
            .insert((old.clone(), method.to_owned()));
        self.removed_operator_classes
            .remove(&(new.clone(), method.to_owned()));
        self.operator_classes.push((new.clone(), class));
        let member = OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_CLASS, old, method);
        self.move_extension_member(member.clone(), member.with_name(&new));
        self.move_named_edges(
            &DependencyIdentity::OperatorClass(old.clone(), method.to_owned()),
            |kind| DependentOperatorClass::registration(&new, method, kind),
        )
    }

    fn move_family(
        &mut self,
        key: &OperatorFamilyKey,
        ns: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let new = key.name().replace_schema(ns);
        let family = self
            .operator_family(key)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        self.operator_families.insert(key.clone(), None);
        self.operator_families.insert(
            OperatorFamilyKey::new(new.clone(), key.method()),
            Some(family),
        );
        let member = OwnershipIdentity::with_access_method(
            ObjectKind::OPERATOR_FAMILY,
            key.name(),
            key.method(),
        );
        self.move_extension_member(member.clone(), member.with_name(&new));
        self.move_named_edges(&DependencyIdentity::OperatorFamily(key.clone()), |kind| {
            DependentOperatorFamily::registration(
                &OperatorFamilyKey::new(new.clone(), key.method()),
                kind,
            )
        })
    }
    fn move_configuration(
        &mut self,
        id: TextSearchConfigurationId,
        ns: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let old = self
            .text_search_configuration_key(id)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        let new = old.replace_schema(ns);
        let value = self
            .text_search_configuration(&old)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        move_binding(&mut self.text_search_configurations, &old, &new, value);
        self.rename_extension_member(ObjectKind::TEXT_SEARCH_CONFIGURATION, &old, &new);
        Ok(())
    }

    fn move_dictionary(&mut self, old: &FullName, ns: &SchemaName) -> Result<(), AnalysisError> {
        let new = old.replace_schema(ns);
        let value = self
            .text_search_dictionary(old)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        move_binding(&mut self.text_search_dictionaries, old, &new, value);
        self.rename_extension_member(ObjectKind::TEXT_SEARCH_DICTIONARY, old, &new);
        self.move_named_edges(
            &DependencyIdentity::TextSearchDictionary(old.clone()),
            |kind| DependentTextSearchDictionary::registration(&new, kind),
        )
    }

    fn move_template(&mut self, old: &FullName, ns: &SchemaName) -> Result<(), AnalysisError> {
        let new = old.replace_schema(ns);
        let value = self
            .text_search_template(old)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        move_binding(&mut self.text_search_templates, old, &new, value);
        self.rename_extension_member(ObjectKind::TEXT_SEARCH_TEMPLATE, old, &new);
        self.move_named_edges(
            &DependencyIdentity::TextSearchTemplate(old.clone()),
            |kind| DependentTextSearchTemplate::registration(&new, kind),
        )
    }

    fn move_parser(&mut self, old: &FullName, ns: &SchemaName) -> Result<(), AnalysisError> {
        let new = old.replace_schema(ns);
        let value = self
            .text_search_parser(old)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        move_binding(&mut self.text_search_parsers, old, &new, value);
        self.rename_extension_member(ObjectKind::TEXT_SEARCH_PARSER, old, &new);
        self.move_named_edges(&DependencyIdentity::TextSearchParser(old.clone()), |kind| {
            DependentTextSearchParser::registration(&new, kind)
        })
    }

    fn move_collation(&mut self, old: &FullName, ns: &SchemaName) -> Result<(), AnalysisError> {
        let new = old.replace_schema(ns);
        let value = self
            .collation_definition(old)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        move_binding(&mut self.collations.entries, old, &new, value);
        self.rename_extension_member(ObjectKind::COLLATION, old, &new);
        self.move_named_edges(&DependencyIdentity::Collation(old.clone()), |kind| {
            DependentCollation::registration(&new, kind)
        })
    }

    fn move_conversion(&mut self, old: &FullName, ns: &SchemaName) -> Result<(), AnalysisError> {
        let new = old.replace_schema(ns);
        let value = self
            .conversion(old)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        self.conversions.move_binding(old, &new, value);
        self.rename_extension_member(ObjectKind::CONVERSION, old, &new);
        self.move_named_edges(&DependencyIdentity::Conversion(old.clone()), |kind| {
            DependentConversion::registration(&new, kind)
        })
    }

    fn move_operator(
        &mut self,
        identity: &OperatorIdentity,
        ns: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let old = identity
            .name()
            .full_name()
            .ok_or(RekeyError::MissingSource)?;
        let new = old.replace_schema(ns);
        let dest = OperatorName::from_full_name(&new);
        let mut source = self
            .get_operator_op(identity.name(), identity.binary(), true)
            .ok_or(RekeyError::MissingSource)?
            .clone();
        let mut target = self
            .get_operator_op(&dest, identity.binary(), true)
            .cloned()
            .unwrap_or_else(|| {
                if identity.binary() {
                    OperatorDefinition::binary(&[])
                } else {
                    OperatorDefinition::right_unary(&[])
                }
            });
        identity.move_overload(&mut source, &mut target)?;
        let map = if identity.binary() {
            &mut self.binary_operators
        } else {
            &mut self.right_unary_operators
        };
        map.insert(&identity.name().to_name_string(), source);
        map.insert(&dest.to_name_string(), target);
        if let Some(member) = identity.extension_member() {
            self.move_extension_member(member.clone(), member.with_name(&new));
        }
        let operands = identity.operands();
        let renamed = std::sync::Arc::new(OperatorIdentity::from_signature(
            dest,
            operands.left().cloned(),
            operands.right().clone(),
        ));
        self.move_named_edges(&DependencyIdentity::operator(identity), |kind| {
            DependencyRegistration::new(
                DependencyIdentity::Operator(renamed.clone()),
                kind,
                std::sync::Arc::new(DependentOperator::new(renamed.clone())),
            )
        })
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
