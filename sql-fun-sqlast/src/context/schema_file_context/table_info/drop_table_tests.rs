use crate::{
    ast::{Dialect, ObjectKind, StatementNode},
    context::{
        BaseParseContext, ExtensionInfoRead, IndexInfoRead, ObjectInfoRead, OwnershipInfoRead,
        ParseContext, SequenceInfoRead, TableInfoRead, TableInfoWrite, TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyKind, DependencyRemovalSource},
    },
    names::{ColumnName, FullName},
    sem::{DropTable, OwnershipIdentity, TypeReference},
    test_helpers::{
        public_analysis,
        schema_creation::{apply, child, postgres},
        serial,
    },
};

#[test]
fn inherited_drop_clears_both_dependency_directions_and_reuses_names() -> testresult::TestResult {
    let parent = apply(
        serial::context(),
        "CREATE TABLE public.items (id serial PRIMARY KEY);
         CREATE INDEX items_id_idx ON public.items(id);
         CREATE TABLE public.uses_items (id integer REFERENCES public.items,
                                         payload public.items[],
                                         value bigint DEFAULT pg_catalog.nextval('public.items_id_seq'::regclass));
         CREATE VIEW public.items_view AS SELECT id FROM public.items;",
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

    let mut context = child(parent.clone());
    let statement =
        public_analysis::statement("DROP TABLE public.items CASCADE", Dialect::postgres());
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
    assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
    assert!(dropped.object_kind(&name).is_none());
    assert!(!dropped.relation_names().contains(&name));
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
fn unsupported_cascade_preserves_supported_dependents_without_diagnostic_delivery()
-> testresult::TestResult {
    let mut context = apply(
        serial::context(),
        "CREATE EXTENSION ext;
         CREATE TABLE public.items (id serial);
         ALTER EXTENSION ext ADD SEQUENCE public.items_id_seq;
         CREATE FUNCTION public.items_reader(public.items[])
             RETURNS integer LANGUAGE sql AS 'SELECT 1';
         CREATE VIEW public.items_view AS SELECT id FROM public.items;",
    )?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    let statement =
        public_analysis::statement("DROP TABLE public.items CASCADE", Dialect::postgres());
    let StatementNode::DropTable(ast) = statement.node() else {
        panic!("expected DROP TABLE");
    };
    context.begin_parameter_type_analysis();
    let statement = DropTable::analyze_postgres(ast, &mut context)?;
    let diagnostics = context.analysis_state_mut().take_problems();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code(), "drop_table_unsupported_cascade");
    context.finish_analysis(Ok(()))?;
    assert!(statement.postgres_plan().unwrap().application().is_none());
    let context = context.apply_drop_table(&statement)?;
    assert!(context.problems().is_empty());
    assert!(
        context
            .get_table_impl(&FullName::with_schema("public", "items"))
            .is_some()
    );
    assert!(
        context
            .get_view_impl(&FullName::with_schema("public", "items_view"))
            .is_some()
    );
    assert!(
        context
            .get_sequence_impl(&FullName::with_schema("public", "items_id_seq"))
            .is_some()
    );
    assert_eq!(
        context
            .routine_definitions(&FullName::with_schema("public", "items_reader"))
            .len(),
        1
    );
    let context = apply(context, "CREATE TABLE public.later (value public.items[])")?;
    assert!(context.problems().is_empty(), "{:?}", context.problems());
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

#[rstest::rstest]
#[case("RESTRICT", "drop_table_dependency")]
#[case("CASCADE", "drop_table_unsupported_cascade")]
fn extension_owned_sequence_blocks_table_drop_before_application(
    #[case] behavior: &str,
    #[case] expected: &str,
) -> testresult::TestResult {
    let parent = apply(
        serial::context(),
        "CREATE EXTENSION ext;
         CREATE TABLE public.items (id serial);
         ALTER EXTENSION ext ADD SEQUENCE public.items_id_seq;",
    )?;
    assert!(parent.problems().is_empty(), "{:?}", parent.problems());
    let context = apply(
        child(parent.freeze()),
        &format!("DROP TABLE public.items {behavior}"),
    )?;
    assert_eq!(context.problems().len(), 1);
    assert_eq!(context.problems()[0].code(), expected);
    let table = FullName::with_schema("public", "items");
    let sequence = FullName::with_schema("public", "items_id_seq");
    let sequence_member = OwnershipIdentity::named(ObjectKind::SEQUENCE, &sequence);
    assert!(context.get_table_impl(&table).is_some());
    assert!(context.get_sequence_impl(&sequence).is_some());
    assert_eq!(context.extension_membership(&sequence_member), Some("ext"));
    Ok(())
}
