//! Minimal PostgreSQL catalog for event-trigger declaration and removal tests.

use crate::{
    ast::ObjectKind,
    context::SearchPathWrite,
    names::{FullName, SchemaName},
    sem::{FunctionOverloadCollection, OverloadVariant, OwnershipIdentity, TypeReference},
    test_helpers::TestParseContext,
};

pub(crate) fn catalog(version: &str) -> (TestParseContext, OwnershipIdentity) {
    let mut context = TestParseContext::default().with_postgres_version(version);
    context.set_search_path(&[SchemaName::from("public")]);
    let callback = FullName::with_schema("public", "callback");
    let result =
        TypeReference::from_full_name(FullName::with_schema("pg_catalog", "event_trigger"));
    context.setup_type(result.clone());
    let overload = OverloadVariant::new(&Some(result), &Vec::new(), false, false);
    context.set_get_function_impl_result(&callback, &FunctionOverloadCollection::new(&[overload]));
    (
        context,
        OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &callback, &[]),
    )
}
