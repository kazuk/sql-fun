use crate::{
    ast::{Dialect, ObjectKind, StatementNode},
    context::{
        ExtensionInfoRead, IndexInfoRead, ObjectInfoRead, ParseContext, SequenceInfoRead,
        TableInfoRead, TableInfoWrite, TypeInfoRead, ViewInfoRead,
        dependency::{
            DependencyIdentity, DependencyInfoRead, DependencyKind, DependencyRemovalSource,
        },
    },
    names::{ColumnName, FullName},
    sem::{DropTable, OwnershipIdentity, TypeReference},
    test_helpers,
    test_helpers::{apply, postgres, schema_creation_child as child},
};

#[test]
fn inherited_drop_clears_both_dependency_directions_and_reuses_names() -> testresult::TestResult {
    let parent = apply(
        test_helpers::serial_context(),
        "CREATE TABLE public.items (id serial PRIMARY KEY);
         CREATE INDEX items_id_idx ON public.items(id);
         CREATE TABLE public.uses_items (id integer REFERENCES public.items,
                                         payload public.items[],
                                         value bigint DEFAULT pg_catalog.nextval('public.items_id_seq'::regclass));
         CREATE VIEW public.items_view AS SELECT id FROM public.items WHERE NULL::public.items IS NULL;",
    )?;
    assert!(parent.problems().is_empty(), "{:?}", parent.problems());
    let parent = parent.freeze();
    let name = FullName::with_schema("public", "items");
    let array_name = FullName::with_schema("public", "_items");
    let sequence_name = FullName::with_schema("public", "items_id_seq");
    let view_name = FullName::with_schema("public", "items_view");
    let index_name = FullName::with_schema("public", "items_id_idx");
    let id = parent.get_table_impl(&name).unwrap().id();
    let row = parent.type_id_impl(&name).unwrap();
    let table = DependencyIdentity::Table(id);
    let row_type = DependencyIdentity::Type(TypeReference::bound(row, false));
    let array_type = DependencyIdentity::Type(TypeReference::bound(row, true));
    let column = DependencyIdentity::TableColumn(id, ColumnName::from("id"));
    let sequence =
        DependencyIdentity::Sequence(parent.get_sequence_impl(&sequence_name).unwrap().id());
    assert!(parent.dependency_targets(&row_type).contains(&table));
    assert!(parent.dependency_targets(&array_type).contains(&row_type));
    assert!(parent.dependency_targets(&sequence).contains(&column));

    use crate::{StringSpan, context::MutSourcePathWithSpan, sem::SourcePathWithSpan};
    let mut context = child(parent.clone());
    let deletion = SourcePathWithSpan::new("drop.sql", &StringSpan::new(23, 31));
    context.set_source_path_with_span(&deletion);
    let statement = test_helpers::public_analysis_statement(
        "DROP TABLE public.items CASCADE",
        Dialect::postgres(),
    );
    let StatementNode::DropTable(ast) = statement.node() else {
        panic!("expected DROP TABLE");
    };
    context.begin_parameter_type_analysis();
    let drop = DropTable::analyze_postgres(ast, &mut context)?;
    context.finish_analysis(Ok(()))?;
    let plan = drop.postgres_plan().unwrap().application().unwrap();
    let dependent_types: Vec<_> = plan
        .dependents()
        .iter()
        .filter(|edge| edge.dependent() == &row_type || edge.dependent() == &array_type)
        .map(|edge| (edge.dependent(), edge.kind()))
        .collect();
    assert_eq!(
        dependent_types,
        vec![
            (&array_type, DependencyKind::Internal),
            (&row_type, DependencyKind::Internal)
        ]
    );
    let mut dependency_stage = child(parent.clone());
    dependency_stage.apply_dependency_removals(
        plan.dependents(),
        DependencyRemovalSource::from_table_drop(&drop),
    )?;
    assert!(dependency_stage.get_table_by_id(id).is_some());
    assert!(dependency_stage.type_id_impl(&name).is_none());
    assert!(
        dependency_stage
            .array_type_by_catalog_name(&array_name)
            .is_none()
    );
    let dropped = context.apply_drop_table(&drop)?;
    let (removed, location) = dropped
        .inner
        .catalog
        .tables
        .definitions
        .deleted(&name)
        .unwrap();
    assert_eq!(removed.id(), id);
    assert_eq!(location.source_path(), deletion.source_path());
    assert_eq!(location.span(), deletion.span());
    assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
    assert!(dropped.object_kind(&name).is_none());
    assert!(dropped.get_table_impl(&name).is_none());
    assert!(dropped.get_table_by_id(id).is_none());
    assert!(dropped.type_declaration_impl(row).is_none());
    assert!(dropped.array_type_by_catalog_name(&array_name).is_none());
    assert!(dropped.get_sequence_impl(&sequence_name).is_none());
    assert!(dropped.get_view_impl(&view_name).is_none());
    assert!(dropped.get_index_impl(&index_name).is_none());
    for identity in [table, row_type, array_type, column, sequence] {
        assert!(dropped.registered_dependents(&identity).is_empty());
        assert!(dropped.dependency_targets(&identity).is_empty());
    }
    let consumer = FullName::with_schema("public", "uses_items");
    let consumer = dropped.get_table_impl(&consumer).unwrap();
    assert!(!consumer.has_column(&ColumnName::from("payload")));
    assert_eq!(consumer.catalog_inline_foreign_keys().count(), 0);
    assert!(
        dropped
            .dependency_targets(&DependencyIdentity::ColumnDefault(
                consumer.id(),
                ColumnName::from("value")
            ))
            .is_empty()
    );

    let recreated = apply(dropped, "CREATE TABLE public.items (replacement text)")?;
    assert!(
        recreated.problems().is_empty(),
        "{:?}",
        recreated.problems()
    );
    assert_ne!(recreated.get_table_impl(&name).unwrap().id(), id);
    assert_ne!(recreated.type_id_impl(&name), Some(row));
    assert!(recreated.get_table_by_id(id).is_none());
    assert!(recreated.type_declaration_impl(row).is_none());
    assert!(child(parent.clone()).get_table_by_id(id).is_some());
    assert_eq!(parent.type_id_impl(&name), Some(row));
    Ok(())
}

#[test]
fn multi_target_restrict_accounts_for_internal_foreign_keys_and_is_atomic() -> testresult::TestResult
{
    let context = postgres(
        "CREATE TABLE public.items (id integer PRIMARY KEY);
         CREATE TABLE public.consumer (id integer REFERENCES public.items);
         CREATE TABLE public.independent (id integer);",
    )?;
    let items = FullName::with_schema("public", "items");
    let consumer = FullName::with_schema("public", "consumer");
    let independent = FullName::with_schema("public", "independent");
    let context = apply(context, "DROP TABLE public.independent, public.items")?;
    assert_eq!(
        context.problems().last().unwrap().code(),
        "drop_table_dependency"
    );
    assert!(context.get_table_impl(&independent).is_some());
    assert!(context.get_table_impl(&items).is_some());
    let context = apply(
        context,
        "DROP TABLE IF EXISTS public.items, public.consumer, public.items, public.absent",
    )?;
    assert!(context.get_table_impl(&items).is_none());
    assert!(context.get_table_impl(&consumer).is_none());
    assert!(context.get_table_impl(&independent).is_some());
    assert_eq!(context.problems().len(), 1);
    Ok(())
}

#[test]
fn extension_owned_sequence_cascades_to_members_and_surviving_table_columns()
-> testresult::TestResult {
    let mut parent = apply(
        test_helpers::serial_context(),
        "CREATE EXTENSION ext WITH SCHEMA public;
         CREATE EXTENSION ext_consumer;
         CREATE TABLE public.items (id serial);
         CREATE DOMAIN public.payload AS integer;
         CREATE TABLE public.consumer (keep integer, value public.payload);
         CREATE TABLE public.member_table (id integer CONSTRAINT member_pk PRIMARY KEY);
         CREATE INDEX member_idx ON public.member_table (id);
         CREATE TABLE public.member_ref (id integer REFERENCES public.member_table (id));
         CREATE VIEW public.member_view AS SELECT * FROM public.member_table WHERE NULL::public.member_table IS NULL;
         CREATE VIEW public.consumer_view AS SELECT value FROM public.consumer;
         ALTER EXTENSION ext ADD SEQUENCE public.items_id_seq;
         ALTER EXTENSION ext ADD DOMAIN public.payload;
         ALTER EXTENSION ext ADD TABLE public.member_table;
         ALTER EXTENSION ext_consumer ADD VIEW public.member_view;",
    )?;
    assert!(parent.problems().is_empty(), "{:?}", parent.problems());
    parent.register_extension_requirements("ext_consumer", &["ext".to_owned()])?;
    let parent = parent.freeze();
    let table = FullName::with_schema("public", "items");
    let consumer = FullName::with_schema("public", "consumer");
    let payload = FullName::with_schema("public", "payload");
    let member_table = FullName::with_schema("public", "member_table");
    let member_view = FullName::with_schema("public", "member_view");
    let consumer_view = FullName::with_schema("public", "consumer_view");
    let sequence = FullName::with_schema("public", "items_id_seq");
    let sequence_member = OwnershipIdentity::named(ObjectKind::SEQUENCE, &sequence);

    let extension = test_helpers::extension_identity(&parent, "ext");
    let sequence_id =
        DependencyIdentity::Sequence(parent.get_sequence_impl(&sequence).unwrap().id());
    assert!(parent.direct_dependents(&extension).iter().any(|edge| {
        edge.dependent() == &sequence_id && edge.kind() == DependencyKind::ExtensionMember
    }));
    assert!(parent.direct_dependents(&sequence_id).iter().any(|edge| {
        edge.dependent() == &extension && edge.kind() == DependencyKind::ExtensionOwner
    }));

    let detached = apply(
        child(parent.clone()),
        "ALTER EXTENSION ext DROP SEQUENCE public.items_id_seq;",
    )?;
    assert!(detached.extension_membership(&sequence_member).is_none());
    assert!(
        !detached
            .direct_dependents(&extension)
            .iter()
            .any(|edge| { edge.dependent() == &sequence_id })
    );
    assert!(
        !detached
            .direct_dependents(&sequence_id)
            .iter()
            .any(|edge| { edge.dependent() == &extension })
    );
    let detached = apply(detached, "DROP TABLE public.items CASCADE")?;
    assert!(detached.problems().is_empty(), "{:?}", detached.problems());
    assert!(detached.extension_exists("ext"));

    let restricted = apply(child(parent.clone()), "DROP TABLE public.items RESTRICT")?;
    assert_eq!(restricted.problems()[0].code(), "drop_table_dependency");
    assert!(restricted.get_table_impl(&table).is_some());
    assert!(restricted.extension_exists("ext"));

    let dropped = apply(child(parent.clone()), "DROP TABLE public.items CASCADE")?;
    assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
    assert!(!dropped.extension_exists("ext"));
    assert!(!dropped.extension_exists("ext_consumer"));
    assert!(
        dropped
            .direct_dependents(&test_helpers::extension_identity(&parent, "ext"))
            .is_empty()
    );
    assert_eq!(dropped.extension_schema("ext"), None);
    assert_eq!(
        dropped.extension_membership_history(&sequence_member).len(),
        2
    );
    assert!(dropped.get_table_impl(&table).is_none());
    assert!(dropped.get_sequence_impl(&sequence).is_none());
    assert!(dropped.get_type_impl(&payload).is_none());
    assert!(dropped.get_table_impl(&member_table).is_none());
    assert!(
        dropped
            .get_index_impl(&FullName::with_schema("public", "member_idx"))
            .is_none()
    );
    assert!(
        dropped
            .get_index_impl(&FullName::with_schema("public", "member_pk"))
            .is_none()
    );
    assert!(
        dropped
            .get_table_impl(&FullName::with_schema("public", "member_ref"))
            .unwrap()
            .catalog_inline_foreign_keys()
            .next()
            .is_none()
    );
    assert!(dropped.get_view_impl(&member_view).is_none());
    assert!(dropped.get_view_impl(&consumer_view).is_none());
    assert_eq!(
        dropped.get_table_impl(&consumer).unwrap().column_names(),
        [ColumnName::from("keep")],
    );
    assert!(parent.extension_exists("ext"));
    assert_eq!(parent.extension_membership(&sequence_member), Some("ext"));
    assert!(parent.get_table_impl(&table).is_some());
    assert!(parent.get_type_impl(&payload).is_some());

    let recreated = apply(
        dropped,
        "CREATE EXTENSION ext;
         CREATE DOMAIN public.payload AS integer;
         CREATE TABLE public.items (id serial);",
    )?;
    assert!(
        recreated.problems().is_empty(),
        "{:?}",
        recreated.problems()
    );
    assert!(recreated.extension_exists("ext"));
    assert_eq!(recreated.extension_membership(&sequence_member), None);
    assert!(recreated.get_table_impl(&table).is_some());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_drop_masks_inherited_identity_and_allows_recreation() -> testresult::TestResult {
    use crate::test_helpers::{apply_sqlite, sqlite_context};
    let parent = apply_sqlite(sqlite_context(), "CREATE TABLE main.t(id)")?.freeze();
    let name = FullName::with_schema("main", "t");
    let id = parent.get_table_impl(&name).unwrap().id();
    let dropped = apply_sqlite(child(parent.clone()), "DROP TABLE main.T")?;
    assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
    assert!(dropped.get_table_impl(&name).is_none());
    assert!(dropped.get_table_by_id(id).is_none());
    assert!(dropped.object_kind(&name).is_none());
    let skipped = apply_sqlite(dropped, "DROP TABLE IF EXISTS main.t")?;
    let recreated = apply_sqlite(skipped, "CREATE TABLE main.t(other)")?;
    assert!(
        recreated.problems().is_empty(),
        "{:?}",
        recreated.problems()
    );
    assert_ne!(recreated.get_table_impl(&name).unwrap().id(), id);
    assert!(recreated.get_table_by_id(id).is_none());
    assert_eq!(parent.get_table_impl(&name).unwrap().id(), id);
    Ok(())
}
