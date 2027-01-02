use crate::{
    catalog_objects::Cast,
    context::{MutSourcePathWithSpan, ParseContext, RoleInfoWrite, SchemaFileContext},
    sem::{CastContext, PgBuiltInType, Role, TypeReference},
    test_helpers::{
        TestParseContext, schema_layer, serial::register_nextval,
        set_search_path as configure_search_path, source_span,
    },
};

pub(crate) fn catalog() -> SchemaFileContext {
    let mut base = TestParseContext::default();
    register_nextval(&mut base);
    configure_search_path(&mut base, &["public"]);
    base.insert_role(&Role::from("Alias Role"));
    for name in [
        "bool",
        "int2",
        "varchar",
        "internal",
        "regprocedure",
        "regtype",
        "regproc",
        "regoper",
        "regoperator",
        "regnamespace",
        "regrole",
        "regdictionary",
    ] {
        base.setup_type(TypeReference::from_master_type_name(name));
    }
    for name in ["regclass", "regprocedure"] {
        base.set_get_implicit_cast_result(
            &PgBuiltInType::text(),
            &TypeReference::from_master_type_name(name),
            Some(Cast::new(CastContext::implicit())),
        );
    }
    base.set_get_implicit_cast_result(
        &TypeReference::from_master_type_name("int2"),
        &PgBuiltInType::int4(),
        Some(Cast::new(CastContext::implicit())),
    );
    let mut context = schema_layer(std::path::Path::new("oid_alias.sql"), &base.freeze());
    context.set_source_path_with_span(&source_span());
    context
}
