use crate::{
    ast::{CreateTableMode, Dialect},
    catalog_objects::View,
    context::GetSourcePathWithSpan,
    names::{ColumnName, FullName, TableName},
    parse_statements,
    sem::{
        AnalysisError, CreateTable, CreateView, InsertArbiter, InsertInferenceModifiers, SemAst,
        ViewInsertSupport,
    },
    test_helpers::{
        TestParseContext, create_cache_context, insert::catalog,
        set_search_path as configure_search_path,
    },
};

#[cfg(feature = "sqlite")]
pub(crate) fn sqlite_oracle() -> ::rusqlite::Connection {
    let oracle = ::rusqlite::Connection::open_in_memory().unwrap();
    oracle.execute_batch("CREATE TABLE items(id INTEGER, label TEXT); CREATE VIEW writable_items AS SELECT id,label FROM items; CREATE TRIGGER writable_items_insert INSTEAD OF INSERT ON writable_items BEGIN INSERT INTO items VALUES(new.id,new.label); END;").unwrap();
    oracle
}

pub(crate) fn analyze(
    sql: &str,
    dialect: Dialect,
    writable: bool,
    all_columns: bool,
) -> (Result<SemAst, AnalysisError>, TestParseContext) {
    let mut context = catalog(dialect);
    let view = SemAst::from_ast_node(
        &parse_statements("SELECT id, label FROM items", dialect)
            .next()
            .unwrap()
            .unwrap()
            .into_test_node(),
        &mut context,
        &mut create_cache_context(),
    )
    .unwrap();
    let query = view.into_select_statemtnt().unwrap();
    let name = FullName::with_schema("public", "writable_items");
    let view = CreateView::new(&name, &query, false);
    context.set_get_view_impl_result(&name, &Some(View::from(&view)));
    let columns = if all_columns {
        vec![ColumnName::from("id"), ColumnName::from("label")]
    } else {
        vec![ColumnName::from("id")]
    };
    let support = if sql.contains("/* identity */") {
        let definition = context
            .as_catalog()
            .get_table(&TableName::from(FullName::with_schema(
                "public",
                "identity_items",
            )))
            .unwrap()
            .get_column_at(0)
            .unwrap()
            .clone();
        ViewInsertSupport::writable(&[definition], true, true)
    } else if sql.contains("/* rule */") {
        ViewInsertSupport::writable(
            &columns
                .iter()
                .map(|name| view.query().get_result_column_def(name).unwrap())
                .collect::<Vec<_>>(),
            false,
            false,
        )
    } else if writable {
        ViewInsertSupport::writable(
            &columns
                .iter()
                .map(|name| view.query().get_result_column_def(name).unwrap())
                .collect::<Vec<_>>(),
            true,
            dialect == Dialect::postgres(),
        )
    } else {
        ViewInsertSupport::read_only()
    };
    context.set_view_insert_support(&name, &support);
    // A later same-named table must not hide the earlier view.
    let later_name = FullName::with_schema("later", "writable_items");
    let original = context
        .as_catalog()
        .get_table(&TableName::from(FullName::with_schema("public", "items")))
        .unwrap();
    let columns = original
        .column_names()
        .iter()
        .filter_map(|name| original.get_column_def(name).cloned())
        .collect();
    let later_table = CreateTable::new(
        &TableName::from(later_name.clone()),
        columns,
        CreateTableMode::Default,
        false,
        GetSourcePathWithSpan::get_source_path_with_span(original),
    );
    context.set_get_table_impl_result(&later_name, &Some(later_table));
    configure_search_path(&mut context, &["public", "later"]);
    if sql.contains("ON CONFLICT(id)") && dialect == Dialect::postgres() {
        context.expect_conflict_target(&TableName::from(FullName::with_schema("public", "items")));
        context.expect_conflict_modifiers(
            &[InsertInferenceModifiers::new(None, None)],
            &[InsertArbiter::index(&FullName::with_schema(
                "public",
                "items_id_key",
            ))],
        );
    }
    let result = SemAst::from_ast_node(
        &parse_statements(sql, dialect)
            .next()
            .unwrap()
            .unwrap()
            .into_test_node(),
        &mut context,
        &mut create_cache_context(),
    );
    (result, context)
}
