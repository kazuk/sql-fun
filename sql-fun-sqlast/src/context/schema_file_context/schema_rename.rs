//! Move catalog bindings without changing the SQL that defined the objects.
use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, ConflictInfoRead, ForeignTableInfoRead, IndexInfoRead, ObjectInfoRead,
        OperatorFamilyInfoRead, OperatorInfoRead, OwnershipInfoRead, SequenceInfoRead,
        TableInfoRead, TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyKind, DependencyRegistration},
        schema_file_context::{SchemaCatalog, SchemaFileContext, layered_map::RekeyError},
    },
    names::{FullName, OperatorName, SchemaName},
    sem::{
        AnalysisError, IndexId, Kind, OperatorClassId, OperatorFamilyKey, OperatorIdentity,
        OperatorKind, OwnershipIdentity, RenameSchema, TextSearchDictionaryId, TextSearchParserId,
        TextSearchTemplateId, TypeReference,
    },
};
use std::collections::HashSet;

impl SchemaFileContext {
    pub(super) fn rename_schema(mut self, statement: &RenameSchema) -> Result<Self, AnalysisError> {
        if !statement.is_applicable() {
            return Ok(self);
        }
        let old = statement.original();
        let new = statement.destination();
        let catalog = &self.inner.catalog;
        let Some(schema) = catalog.schema_definition(old).cloned() else {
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
        let source = DependencyIdentity::Schema(old.to_owned());
        let target = DependencyIdentity::Schema(new.to_owned());
        let namespace = SchemaName::from(new);
        let dictionaries: Vec<_> = catalog
            .direct_dependents(&source)
            .iter()
            .filter_map(|edge| match edge.dependent() {
                DependencyIdentity::TextSearchDictionary(id) => Some(*id),
                _ => None,
            })
            .collect();
        let parsers = catalog.schema_text_search_parser_moves(&source, &namespace)?;
        let templates = catalog.schema_text_search_template_moves(&source, &namespace)?;
        let classes = catalog.schema_operator_class_moves(&source, old, &namespace)?;
        let mut keys = HashSet::new();
        catalog.visit_schema_keys(&mut |name, method| {
            if name.schema().is_some_and(|schema| schema.as_str() == old) {
                keys.insert((name.clone(), method.map(str::to_owned)));
            }
        });
        for (name, method) in &keys {
            if method.is_none()
                && catalog.get_table_impl(name).is_some()
                && catalog
                    .get_table_impl(&name.replace_schema(&namespace))
                    .is_some()
            {
                return Err(RekeyError::OccupiedDestination.into());
            }
        }
        let catalog = &mut self.inner.catalog;
        catalog.move_schema_types(&source, old, &namespace)?;
        for identity in catalog.registered_schema_routines(old) {
            let destination =
                identity.with_name(&identity.routine_name().replace_schema(&namespace));
            catalog.move_schema_routine(identity, destination)?;
        }
        for (id, replacement) in classes {
            catalog.operator_classes.rekey(id, &replacement)?;
        }
        for (name, method) in keys {
            let replacement = name.replace_schema(&namespace);
            if let Some(method) = method {
                catalog.move_operator_family_key(&name, &replacement, &method)?;
            } else {
                catalog.move_schema_entry(&name, &replacement)?;
                catalog.move_named_bindings(&name, &replacement)?;
            }
        }
        catalog.move_schema_dictionaries(dictionaries, &namespace)?;
        for (id, new) in parsers {
            catalog.text_search_parsers.rename(id, &new)?;
        }
        catalog.move_schema_conversions(&source, &namespace)?;
        catalog.move_schema_configurations(&source, &namespace)?;
        for (id, new) in templates {
            catalog.text_search_templates.rename(id, &new)?;
        }
        catalog.move_schema_dependencies(&source, &target, new);
        catalog.rename_extension_member(ObjectKind::SCHEMA, &original, &destination);
        catalog.schemas.insert(old, None);
        catalog.schemas.insert(new, Some(schema));
        catalog.schema_comments.insert(&old_key, None);
        catalog.schema_comments.insert(&new_key, comment);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ConflictInfoRead, ConversionInfoRead, ForeignDataWrapperInfoRead,
            ForeignServerInfoRead, ForeignTableInfoRead, IndexInfoRead, ObjectInfoRead,
            OperatorFamilyInfoRead, OperatorInfoRead, OwnershipInfoRead, ParseContext,
            SchemaFileContext, SequenceInfoRead, TableInfoRead, TextSearchConfigurationInfoRead,
            TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead,
            TypeInfoRead, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::{FullName, OperatorName},
        sem::{ColumnConstraintTrait, OperatorFamilyKey, OperatorKind, ViewInsertSupport},
        test_helpers::{
            apply, heavy, ownership_context, postgres, schema_creation_child as child,
            schema_postgres,
        },
    };

    #[test]
    fn ordering_only_member_follows_operator_schema_in_a_child() -> testresult::TestResult {
        use crate::sem::{OperatorLookupService, TypeReference};
        // Use the shipped distance function and B-tree ordering family.
        let parent = apply(
            child(heavy::selected_root()?),
            "CREATE SCHEMA measures;
             CREATE SCHEMA families;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER pg_catalog.gisthandler;
             CREATE OPERATOR measures.<#> (LEFTARG=point, RIGHTARG=point, FUNCTION=pg_catalog.point_distance);
             CREATE OPERATOR FAMILY families.spatial USING gist;
             ALTER OPERATOR FAMILY families.spatial USING gist ADD
                OPERATOR 15 measures.<#> (point, point) FOR ORDER BY pg_catalog.float_ops;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let renamed = apply(
            child(parent.clone()),
            "ALTER SCHEMA measures RENAME TO distances;",
        )?;
        assert!(renamed.problems().is_empty(), "{:?}", renamed.problems());
        let renamed = renamed.freeze();
        let key = OperatorFamilyKey::new(FullName::with_schema("families", "spatial"), "gist");
        let point = TypeReference::from_master_type_name("point");
        for (snapshot, schema) in [(&renamed, "distances"), (&parent, "measures")] {
            let family = snapshot.operator_family(&key).unwrap();
            let member = family.members().next().unwrap();
            let name = FullName::with_schema(schema, "<#>");
            assert_eq!(member.name(), Some(name.clone()));
            assert!(member.order_family().is_some());
            let service = OperatorLookupService::new(snapshot);
            let (identity, _) = service
                .exact(&OperatorName::from_full_name(&name), Some(&point), &point)
                .unwrap();
            assert_eq!(service.search_strategies(&identity, &key), Some(vec![]));
            assert_eq!(snapshot.operator_registrations(&identity).len(), 1);
        }
        Ok(())
    }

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
    fn schema_move_preserves_global_wrapper_across_layers() -> testresult::TestResult {
        let parent = schema_postgres(
            "CREATE SCHEMA src;
             CREATE FOREIGN DATA WRAPPER src;
             CREATE SERVER srv FOREIGN DATA WRAPPER src;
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
        let server = DependencyIdentity::foreign_server(parent.foreign_server("srv").unwrap().id());
        let wrapper = parent.foreign_data_wrapper_id("src").unwrap();
        let assert_moved = |context: &SchemaFileContext| {
            assert!(context.problems().is_empty(), "{:?}", context.problems());
            assert_eq!(context.foreign_data_wrapper_id("src"), Some(wrapper));
            assert!(
                context
                    .dependency_targets(&server)
                    .contains(&DependencyIdentity::foreign_data_wrapper(wrapper))
            );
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
             CREATE TABLE src.replacement(i integer);
             CREATE INDEX idx ON src.t(i);
             CREATE SEQUENCE src.seq;
             CREATE VIEW src.v AS SELECT i FROM src.t;
             ALTER VIEW src.v ALTER COLUMN i SET DEFAULT 42;",
        )?
        .freeze();
        let old = FullName::with_schema("src", "t");
        let new = FullName::with_schema("dst", "t");
        let table = parent.get_table_impl(&old).unwrap().id();
        let replacement = parent
            .get_table_impl(&FullName::with_schema("src", "replacement"))
            .unwrap()
            .id();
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
        let mut context = apply(
            context,
            r#"CREATE OR REPLACE RULE "_RETURN" AS ON SELECT TO dst.v DO INSTEAD SELECT i FROM dst.replacement"#,
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.get_table_impl(&old).is_none());
        assert_eq!(context.get_table_by_id(table).unwrap().0, &new);
        assert_eq!(
            context.get_view_by_id(view).unwrap().0,
            &FullName::with_schema("dst", "v")
        );
        assert!(
            context
                .get_view_impl(&FullName::with_schema("src", "v"))
                .is_none()
        );
        let dependencies = context.dependency_targets(&DependencyIdentity::View(view));
        assert!(dependencies.contains(&DependencyIdentity::TableColumn(replacement, "i".into())));
        assert!(!dependencies.contains(&DependencyIdentity::TableColumn(table, "i".into())));
        let view_name = FullName::with_schema("dst", "v");
        let support = ViewInsertSupport::analyze(&mut context, &view_name)?.unwrap();
        let column = support.column_definition(&"i".into()).unwrap();
        let default = column
            .constraints()
            .iter()
            .find_map(|value| value.as_default())
            .unwrap();
        assert_eq!(default.table_name(), &view_name.clone().into());
        let inherited = context.freeze();
        let invalid = apply(
            child(inherited.clone()),
            "ALTER VIEW dst.v ALTER COLUMN missing SET DEFAULT 1",
        )?;
        let context = child(inherited);
        assert_eq!(invalid.problems().len(), 1);
        assert_eq!(
            invalid.problems()[0].view_problem(),
            Some(
                &::sql_fun_core::analysis_problem::ViewProblem::unknown_default_column(
                    &view_name, "missing",
                )
            )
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
        let context = apply(
            child(parent),
            "ALTER SCHEMA src RENAME TO dst; CREATE SCHEMA src; DROP EXTENSION bundle CASCADE;",
        )?;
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
            child(heavy::selected_root()?),
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let record = parent
            .type_id_impl(&FullName::with_schema("src", "record_type"))
            .unwrap();
        let dictionary = parent
            .text_search_dictionary(&FullName::with_schema("src", "words"))
            .unwrap()
            .id();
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
        let renamed = context.text_search_dictionary_by_id(dictionary).unwrap();
        assert_eq!(renamed.name(), &FullName::with_schema("dst", "words"));
        assert!(
            context
                .dependency_targets(&DependencyIdentity::TextSearchDictionary(dictionary))
                .contains(&DependencyIdentity::Schema("dst".into()))
        );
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
                context
                    .text_search_dictionary(&name("words"))
                    .map(|entry| entry.id()),
                if visible { Some(dictionary) } else { None }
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
                    .get_operator_op(
                        &OperatorName::from_full_name(&name("%%")),
                        OperatorKind::Binary
                    )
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
            let kind = if definition.is_domain() {
                ObjectKind::DOMAIN
            } else {
                ObjectKind::TYPE
            };
            let name = name.clone();
            let replacement = name.replace_schema(namespace);
            self.types.rekey(&name, &replacement)?;
            self.rename_generated_array(&replacement);
            self.rename_extension_member(kind, &name, &replacement);
        }
        Ok(())
    }

    fn move_schema_conversions(
        &mut self,
        source: &DependencyIdentity,
        namespace: &SchemaName,
    ) -> Result<(), RekeyError> {
        let ids: Vec<_> = self
            .registered_dependents(source)
            .iter()
            .filter_map(|edge| match edge.dependent() {
                DependencyIdentity::Conversion(id) => Some(*id),
                _ => None,
            })
            .collect();
        for id in ids {
            self.conversions.rename(id, namespace)?;
        }
        Ok(())
    }

    fn move_schema_dictionaries(
        &mut self,
        dictionaries: Vec<TextSearchDictionaryId>,
        namespace: &SchemaName,
    ) -> Result<(), RekeyError> {
        for id in dictionaries {
            let dictionary = self
                .text_search_dictionaries
                .by_id(id)
                .ok_or(RekeyError::MissingSource)?;
            let old = dictionary.name().clone();
            self.text_search_dictionaries
                .rename(&old, &old.replace_schema(namespace))?;
        }
        Ok(())
    }

    fn move_schema_configurations(
        &mut self,
        source: &DependencyIdentity,
        namespace: &SchemaName,
    ) -> Result<(), AnalysisError> {
        let ids: Vec<_> = self
            .registered_dependents(source)
            .iter()
            .filter_map(|edge| {
                let DependencyIdentity::TextSearchConfiguration(id) = edge.dependent() else {
                    return None;
                };
                Some(*id)
            })
            .collect();
        for id in ids {
            if let Some((name, _)) = self.text_search_configurations.by_id(id) {
                let destination = name.replace_schema(namespace);
                self.text_search_configurations
                    .rekey(&name.clone(), &destination)?;
            }
        }
        Ok(())
    }

    fn move_schema_dependencies(
        &mut self,
        source: &DependencyIdentity,
        target: &DependencyIdentity,
        new: &str,
    ) {
        for owner in self.dependency_targets(source).to_vec() {
            if matches!(owner, DependencyIdentity::Extension(_)) {
                self.unregister_dependency(&owner, source);
                self.register_dependency(
                    owner,
                    DependencyRegistration::schema_removal(new, DependencyKind::ExtensionMember),
                );
            }
        }
        self.rekey_dependency_target(source, target);
    }

    fn schema_text_search_parser_moves(
        &self,
        source: &DependencyIdentity,
        namespace: &SchemaName,
    ) -> Result<Vec<(TextSearchParserId, FullName)>, RekeyError> {
        self.registered_dependents(source)
            .iter()
            .filter_map(|edge| edge.dependent().text_search_parser_id())
            .map(|id| {
                let parser = self
                    .text_search_parsers
                    .by_id(id)
                    .ok_or(RekeyError::MissingSource)?;
                let old = parser.name();
                let new = old.replace_schema(namespace);
                if self.text_search_parsers.get(&new).is_some() {
                    return Err(RekeyError::OccupiedDestination);
                }
                Ok((id, new))
            })
            .collect()
    }

    fn schema_text_search_template_moves(
        &self,
        source: &DependencyIdentity,
        namespace: &SchemaName,
    ) -> Result<Vec<(TextSearchTemplateId, FullName)>, RekeyError> {
        self.registered_dependents(source)
            .iter()
            .filter_map(|edge| edge.dependent().text_search_template_id())
            .map(|id| {
                let template = self
                    .text_search_templates
                    .by_id(id)
                    .ok_or(RekeyError::MissingSource)?;
                let old = template.name();
                let new = old.replace_schema(namespace);
                if self.text_search_templates.get(&new).is_some() {
                    return Err(RekeyError::OccupiedDestination);
                }
                Ok((id, new))
            })
            .collect()
    }

    fn schema_operator_class_moves(
        &self,
        source: &DependencyIdentity,
        schema: &str,
        namespace: &SchemaName,
    ) -> Result<Vec<(OperatorClassId, FullName)>, RekeyError> {
        let mut moves = Vec::new();
        for edge in self.registered_dependents(source) {
            let DependencyIdentity::BoundOperatorClass(id) = edge.dependent() else {
                continue;
            };
            if edge.kind() != DependencyKind::Normal {
                continue;
            }
            let class = self
                .operator_classes
                .by_id(*id)
                .ok_or(RekeyError::MissingSource)?;
            let name = class.qualified_name();
            if name.schema().is_none_or(|part| part.as_str() != schema) {
                return Err(RekeyError::MissingSource);
            }
            let destination = name.replace_schema(namespace);
            if self
                .operator_class_definition(&destination, class.access_method())
                .is_some()
            {
                return Err(RekeyError::OccupiedDestination);
            }
            moves.push((*id, destination));
        }
        Ok(moves)
    }

    fn move_operator_family_key(
        &mut self,
        old: &FullName,
        new: &FullName,
        method: &str,
    ) -> Result<(), RekeyError> {
        let key = OperatorFamilyKey::new(old.clone(), method);
        let destination = OperatorFamilyKey::new(new.clone(), method);
        if self.operator_family(&key).is_none() {
            return Ok(());
        }
        if self.operator_family(&destination).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        let target = DependencyIdentity::OperatorFamily(key.clone());
        let replacement = DependencyIdentity::OperatorFamily(destination.clone());
        let classes: Vec<_> = self
            .registered_dependents(&target)
            .iter()
            .filter_map(|edge| match edge.dependent() {
                DependencyIdentity::BoundOperatorClass(id) => Some(*id),
                _ => None,
            })
            .collect();
        for id in &classes {
            let class = self
                .operator_classes
                .by_id(*id)
                .ok_or(RekeyError::MissingSource)?;
            if !class.belongs_to(&key) {
                return Err(RekeyError::MissingSource);
            }
        }

        self.clear_operator_family_registrations(&key);
        self.operator_families.rekey(&key, destination.clone())?;
        for id in classes {
            self.operator_classes.move_family(id, &destination)?;
        }
        self.rekey_dependency_target(&target, &replacement);
        let family = self
            .operator_family(&destination)
            .expect("moved family")
            .clone();
        self.register_operator_family(&family);
        let member =
            OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_FAMILY, old, method);
        self.move_extension_member(member.clone(), member.with_name(new));
        Ok(())
    }

    #[cfg(test)]
    fn move_access_method_keys(
        &mut self,
        old: &FullName,
        new: &FullName,
        method: &str,
    ) -> Result<(), RekeyError> {
        let class = self.operator_classes.id(old, method);
        if class.is_some() && self.operator_class_definition(new, method).is_some() {
            return Err(RekeyError::OccupiedDestination);
        }
        self.move_operator_family_key(old, new, method)?;
        if let Some(id) = class {
            self.operator_classes.rekey(id, new)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_operator_family_move {
    use crate::{
        ast::ObjectKind,
        catalog_objects::OperatorFamily as InstalledFamily,
        context::{
            BaseParseContext, ConflictInfoRead, ExtensionInfoRead, FrozenBaseContext,
            OperatorFamilyInfoRead, ParseContext,
            dependency::DependencyIdentity,
            schema_file_context::{SchemaCatalog, layered_map::RekeyError},
        },
        names::{FullName, SchemaName},
        sem::{OperatorFamily, OperatorFamilyKey, OwnershipIdentity, PgBuiltInType},
        test_helpers::{Masters, apply, schema_creation_child},
    };

    fn assert_bindings_unchanged(
        catalog: &SchemaCatalog,
        base: &FrozenBaseContext,
        name: &FullName,
    ) {
        let family = OperatorFamilyKey::new(name.clone(), "btree");
        assert_eq!(
            catalog.operator_class_definition(name, "btree"),
            base.operator_class_definition(name, "btree")
        );
        assert_eq!(
            catalog.operator_family(&family),
            base.operator_family(&family)
        );
        if base.operator_family(&family).is_some() {
            assert_eq!(
                catalog.operator_families.checked_id(&family),
                base.operator_families().unwrap().checked_id(&family)
            );
        }
        for target in [
            DependencyIdentity::OperatorFamily(family),
            DependencyIdentity::operator_class(base, name, "btree"),
        ] {
            assert_eq!(
                catalog.direct_dependencies(&target),
                base.direct_dependencies(&target)
            );
            assert_eq!(
                catalog.direct_dependents(&target),
                base.direct_dependents(&target)
            );
        }
        for kind in [ObjectKind::OPERATOR_FAMILY, ObjectKind::OPERATOR_CLASS] {
            let identity = OwnershipIdentity::with_access_method(kind, name, "btree");
            assert_eq!(
                catalog.extension_membership(&identity),
                base.extension_membership(&identity)
            );
        }
    }

    #[test]
    fn collision_preserves_class_family_and_edges_before_successful_move() -> testresult::TestResult
    {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let mut context = apply(context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE SCHEMA other;
             CREATE OPERATOR FAMILY other.family USING btree;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);")?;
        context.enter_extension_script("probe", Some("public"));
        let parent = apply(
            context,
            "CREATE OPERATOR CLASS public.family FOR TYPE integer USING btree
                 AS OPERATOR 3 === (integer, integer);",
        )?
        .freeze();
        let old = FullName::with_schema("public", "family");
        let occupied = FullName::with_schema("other", "family");
        let new = FullName::with_schema("other", "moved");
        let key = OperatorFamilyKey::new(old.clone(), "btree");
        let other = OperatorFamilyKey::new(occupied.clone(), "btree");
        let moved = OperatorFamilyKey::new(new.clone(), "btree");
        let id = parent.operator_families().unwrap().checked_id(&key);
        let class_id = parent.operator_class_id(&old, "btree").unwrap();
        let class_owner = OwnershipIdentity::OperatorClass(class_id);
        assert_eq!(parent.extension_membership(&class_owner), Some("probe"));
        let operator = parent
            .operator_family(&key)
            .unwrap()
            .removal_registrations()[0]
            .operator()
            .clone();
        // The destination class belongs to another family, leaving its own family key vacant.
        let class_destination = FullName::with_schema("other", "occupied");
        let with_class = apply(
            schema_creation_child(parent.clone()),
            "CREATE OPERATOR CLASS other.occupied FOR TYPE integer USING btree
                 FAMILY other.family AS OPERATOR 4 public.=== (integer, integer);",
        )?
        .freeze();
        assert!(
            with_class
                .operator_class_definition(&class_destination, "btree")
                .is_some()
        );
        assert!(
            with_class
                .operator_family(&OperatorFamilyKey::new(class_destination.clone(), "btree"))
                .is_none()
        );
        assert!(
            parent
                .operator_class_definition(&occupied, "btree")
                .is_none()
        );
        assert!(parent.operator_family(&other).is_some());
        assert!(parent.operator_class_definition(&old, "btree").is_some());
        for (base, destination) in [(&parent, &occupied), (&with_class, &class_destination)] {
            let mut child = schema_creation_child(base.clone());
            let catalog = &mut child.inner.catalog;
            assert_eq!(
                catalog.move_access_method_keys(&old, destination, "btree"),
                Err(RekeyError::OccupiedDestination)
            );
            for name in [&old, &occupied, &class_destination] {
                assert_bindings_unchanged(catalog, base, name);
            }
            assert_eq!(
                catalog.operator_registrations(&operator),
                base.operator_registrations(&operator)
            );
        }
        let member =
            OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_FAMILY, &old, "btree");
        assert_eq!(parent.extension_membership(&member), Some("probe"));
        let mut child = schema_creation_child(parent.clone());
        let catalog = &mut child.inner.catalog;
        catalog.move_access_method_keys(&old, &new, "btree")?;
        assert!(catalog.operator_family(&key).is_none());
        assert_eq!(catalog.operator_families.checked_id(&moved), id);
        let class = catalog.operator_class_by_id(class_id).unwrap();
        assert_eq!(class.qualified_name(), new);
        assert_eq!(class.family().qualified_name(), new);
        assert_eq!(catalog.operator_class_id(&new, "btree"), Some(class_id));
        assert_eq!(catalog.extension_membership(&class_owner), Some("probe"));
        assert_eq!(
            parent
                .operator_class_by_id(class_id)
                .unwrap()
                .qualified_name(),
            old
        );
        assert_eq!(
            catalog.operator_registrations(&operator)[0].family(),
            &moved
        );
        assert_eq!(
            catalog.extension_membership(&member.with_name(&new)),
            Some("probe")
        );
        let mut replacement = schema_creation_child(parent.clone());
        let family =
            InstalledFamily::from_definition(&OperatorFamily::new(key.clone()), &replacement);
        replacement.inner.catalog.store_operator_family(&family);
        assert_eq!(replacement.catalog().operator_families.checked_id(&key), id);
        assert!(replacement.operator_registrations(&operator).is_empty());
        assert_eq!(parent.operator_families().unwrap().checked_id(&key), id);
        assert_eq!(parent.operator_registrations(&operator).len(), 1);
        Ok(())
    }
}

impl SchemaCatalog {
    fn move_named_bindings(&mut self, old: &FullName, new: &FullName) -> Result<(), RekeyError> {
        self.move_operator_bindings(old, new)?;
        if self.collations.rename_for_schema(old, new)? {
            self.rename_extension_member(ObjectKind::COLLATION, old, new);
        }

        Ok(())
    }

    // Drop dependencies are installed for local DDL only. The keyed catalog
    // read also includes extracted families and ordering-only registrations.
    fn member_families(&self, old: &OperatorName) -> HashSet<OperatorFamilyKey> {
        let mut keys = HashSet::new();
        let Some(definition) = self.get_operator_op(old, OperatorKind::Binary) else {
            return keys;
        };
        let Some(entries) = definition.as_binary() else {
            return keys;
        };
        for entry in entries {
            let operator =
                OperatorIdentity::bound(old, Some(entry.left_arg_type()), entry.right_arg_type());
            for registration in self.operator_registrations(&operator) {
                keys.insert(registration.family().clone());
            }
        }
        keys
    }

    fn move_operator_members(&mut self, old: &OperatorName, new: &OperatorName) {
        for key in self.member_families(old) {
            if let Some(mut family) = self.operator_family(&key).cloned() {
                family.rename_member_operator(old, new);
                self.store_operator_family(&family);
            }
        }
    }

    fn move_exclusion_operators(&mut self, old: &OperatorName, new: &OperatorName) {
        let Some(definition) = self.get_operator_op(old, OperatorKind::Binary).cloned() else {
            return;
        };
        let Some(entries) = definition.as_binary() else {
            return;
        };
        for entry in entries {
            let left = Some(entry.left_arg_type());
            let right = entry.right_arg_type();
            let previous = OperatorIdentity::bound(old, left, right);
            let replacement = OperatorIdentity::bound(new, left, right);
            self.move_exclusion_overload(&previous, &replacement);
        }
    }

    fn move_exclusion_overload(
        &mut self,
        previous: &OperatorIdentity,
        replacement: &OperatorIdentity,
    ) {
        let source = DependencyIdentity::operator(previous);
        for edge in self.registered_dependents(&source).to_vec() {
            if let DependencyIdentity::Index(id) = edge.dependent() {
                self.update_exclusion_owner(*id, previous, replacement);
            }
        }
        self.rekey_dependency_target(&source, &DependencyIdentity::operator(replacement));
    }

    fn update_exclusion_owner(
        &mut self,
        id: IndexId,
        previous: &OperatorIdentity,
        replacement: &OperatorIdentity,
    ) {
        let Some(index) = self.get_index_by_id(id) else {
            return;
        };
        let (Some(table_id), Some(owner)) = (index.target().table_id(), index.owning_constraint())
        else {
            return;
        };
        let Some((name, table)) = self.get_table_by_id(table_id) else {
            return;
        };
        let name = name.clone();
        let mut updated = table.clone();
        updated.rename_exclusion_operator(owner, previous, replacement);
        self.store_table(&name, &updated);
    }

    fn move_operator_bindings(&mut self, old: &FullName, new: &FullName) -> Result<(), RekeyError> {
        let operator = OperatorName::from_full_name(old);
        let destination = OperatorName::from_full_name(new);
        let plan = self.operators.prepare_move(&operator, &destination)?;
        self.move_exclusion_operators(&operator, &destination);
        self.move_operator_members(&operator, &destination);
        self.operators.commit_move(plan);
        Ok(())
    }
}

#[cfg(test)]
mod test_move_operator_bindings {
    use crate::{
        context::{
            BaseParseContext, IndexInfoRead, OperatorFamilyInfoRead, OperatorInfoRead,
            ParseContext, TableInfoRead, dependency::DependencyIdentity,
            schema_file_context::layered_map::RekeyError,
        },
        names::{FullName, OperatorName},
        sem::{Constraint, OperatorIdentity, OperatorKind},
        test_helpers::{apply, heavy, name, schema_creation_child},
    };

    #[test]
    fn rejected_move_preserves_consumers_and_catalog() -> testresult::TestResult {
        let parent = apply(
            heavy::exclusion_operator_catalog()?,
            "CREATE SCHEMA dst;
             CREATE OPERATOR dst.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=pg_catalog.int4eq);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let mut child = schema_creation_child(parent.clone());
        let catalog = &mut child.inner.catalog;
        let old = FullName::with_schema("ops", "===");
        let new = FullName::with_schema("dst", "===");
        assert_eq!(
            catalog.move_operator_bindings(&old, &new),
            Err(RekeyError::OccupiedDestination)
        );
        let index = DependencyIdentity::Index(parent.get_index_impl(&name("ex")).unwrap().id());
        assert_eq!(
            catalog.direct_dependencies(&index),
            parent.direct_dependencies(&index)
        );
        let Some(Constraint::Exclusion(exclusion)) =
            catalog.get_table_impl(&name("t")).unwrap().constraint("ex")
        else {
            panic!("missing exclusion")
        };
        let identity = exclusion.operators().next().unwrap().identity().unwrap();
        assert_eq!(identity.name(), &OperatorName::from_full_name(&old));
        let target = DependencyIdentity::operator(identity);
        assert!(catalog.dependency_targets(&index).contains(&target));
        assert_eq!(
            catalog.direct_dependents(&target),
            parent.direct_dependents(&target)
        );
        let registrations = parent.operator_registrations(identity);
        assert!(!registrations.is_empty());
        assert_eq!(catalog.operator_registrations(identity), registrations);
        for registration in registrations {
            assert_eq!(
                catalog.operator_family(registration.family()),
                parent.operator_family(registration.family())
            );
        }
        for name in [&old, &new] {
            let operator = OperatorName::from_full_name(name);
            let group = catalog
                .get_operator_op(&operator, OperatorKind::Binary)
                .unwrap();
            assert_eq!(
                group.as_binary(),
                parent
                    .get_operator_op(&operator, OperatorKind::Binary)
                    .unwrap()
                    .as_binary()
            );
            let operands = identity.operands();
            let exact = OperatorIdentity::bound(&operator, operands.left(), operands.right());
            assert_eq!(
                catalog.operators.checked_id(&exact),
                parent.operators().unwrap().checked_id(&exact)
            );
            assert_eq!(
                catalog.operator_links(&exact),
                parent.operator_links(&exact)
            );
        }
        Ok(())
    }
}

impl SchemaCatalog {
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
