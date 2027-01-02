use crate::{
    context::{ParseContext, SchemaFileContext},
    names::FullName,
    sem::{PgBuiltInType, TypeReference},
    test_helpers::{TestParseContext, schema_creation, set_search_path as configure_search_path},
};

pub(crate) fn context() -> SchemaFileContext {
    let mut base = TestParseContext::default();
    configure_search_path(&mut base, &["public"]);
    for ty in [
        PgBuiltInType::int4(),
        PgBuiltInType::bool(),
        TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", "cstring"), false),
        TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", "internal"), false),
    ] {
        base.setup_type(ty);
    }
    schema_creation::child(base.freeze())
}
