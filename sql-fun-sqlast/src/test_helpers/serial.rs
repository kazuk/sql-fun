//! Minimal catalog for serial declaration and schema transition tests.
use crate::{
    catalog_objects::Cast,
    context::{
        BaseParseContext, MutSourcePathWithSpan, ParseContext, SchemaFileContext, TableInfoRead,
        dependency::DependencyIdentity,
    },
    names::{ColumnName, FullName},
    sem::{
        CastContext, ColumnConstraint, ColumnDefinition, DefaultColumnConstraint,
        FunctionOverloadCollection, FunctionParam, OverloadVariant, PgBuiltInType, SemScalarExpr,
        TypeReference,
    },
    test_helpers::{TestParseContext, schema_layer, source_span},
};

use crate::test_helpers::set_search_path as configure_search_path;
pub(crate) fn context() -> SchemaFileContext {
    let mut base = TestParseContext::default();
    configure_search_path(&mut base, &["public"]);
    register_nextval(&mut base);
    let mut context = schema_layer(std::path::Path::new("serial.sql"), &base.freeze());
    context.set_source_path_with_span(&source_span());
    context
}
pub(crate) fn register_nextval(base: &mut TestParseContext) {
    for ty in [
        TypeReference::from_full_name(FullName::with_schema("pg_catalog", "int2")),
        PgBuiltInType::int4(),
        PgBuiltInType::int8(),
        PgBuiltInType::text(),
        TypeReference::from_full_name(FullName::with_schema("pg_catalog", "regclass")),
    ] {
        base.setup_type(ty);
    }
    base.set_get_implicit_cast_result(
        &PgBuiltInType::text(),
        &TypeReference::from_full_name(FullName::with_schema("pg_catalog", "regclass")),
        Some(Cast::new(CastContext::implicit())),
    );
    let overload = OverloadVariant::new(
        &Some(PgBuiltInType::int8()),
        &vec![FunctionParam::new_input_param(
            &None,
            &Some(TypeReference::from_full_name(FullName::with_schema(
                "pg_catalog",
                "regclass",
            ))),
            &None,
        )],
        true,
        false,
    );
    base.set_get_function_impl_result(
        &FullName::with_schema("pg_catalog", "nextval"),
        &FunctionOverloadCollection::new(&[overload]),
    );
}
/// Isolate sequence bindings from the routine invoked by a default expression.
pub(crate) fn sequence_targets(targets: &[DependencyIdentity]) -> Vec<DependencyIdentity> {
    targets
        .iter()
        .filter(|target| matches!(target, DependencyIdentity::Sequence(_)))
        .cloned()
        .collect()
}

pub(crate) fn assert_view_sequence_cascade(
    parent: &dyn BaseParseContext,
    child: &dyn BaseParseContext,
    view: &FullName,
) {
    let sequence = FullName::with_schema("public", "counter");
    let table = FullName::with_schema("public", "sequence_consumer");
    let id = ColumnName::from("id");
    let view_column = DependencyIdentity::ViewColumn(
        parent.get_view_impl(view).unwrap().id(),
        ColumnName::from("n"),
    );
    let sequence_id =
        DependencyIdentity::Sequence(parent.get_sequence_impl(&sequence).unwrap().id());
    let default_id = DependencyIdentity::ColumnDefault(
        TableInfoRead::get_table_impl(parent, &table).unwrap().id(),
        id.clone(),
    );
    assert!(parent.get_view_impl(view).is_some());
    assert!(child.get_view_impl(view).is_none());
    assert!(parent.get_sequence_impl(&sequence).is_some());
    assert!(child.get_sequence_impl(&sequence).is_none());

    for (target, dependent) in [(&view_column, &sequence_id), (&sequence_id, &default_id)] {
        assert!(parent.dependency_targets(dependent).contains(target));
        assert_eq!(
            parent.registered_dependents(target)[0].dependent(),
            dependent
        );
        assert!(child.dependency_targets(dependent).is_empty());
        assert!(child.registered_dependents(target).is_empty());
    }

    for (catalog, has_default) in [(parent, true), (child, false)] {
        let column = catalog
            .get_table_impl(&table)
            .unwrap()
            .get_column_def(&id)
            .unwrap();
        assert_eq!(column.default_expression().is_some(), has_default);
    }
}

impl ColumnDefinition {
    pub(crate) fn serial_default_expression(&self) -> Option<&SemScalarExpr> {
        self.constraints()
            .iter()
            .find_map(ColumnConstraint::as_default)
            .map(DefaultColumnConstraint::expr)
    }
}
