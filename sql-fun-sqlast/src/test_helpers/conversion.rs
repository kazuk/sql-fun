use crate::{
    context::{ParseContext, SchemaFileContext, SearchPathWrite},
    names::{FullName, SchemaName},
    sem::{PgBuiltInType, TypeReference},
    test_helpers::{TestParseContext, schema_creation},
};

pub(crate) fn context() -> SchemaFileContext {
    let mut base = TestParseContext::default();
    base.set_search_path(&[SchemaName::from("public")]);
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
