use crate::catalog_objects::Cast;
pub(crate) use crate::test_helpers::collate::query;

use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::View,
    context::{ParseContext, SchemaFileContext},
    names::{ColumnName, FullName, SchemaName},
    sem::{
        AnalysisError, CastContext, ColumnDefinition, CreateTableAs, CreateView, OverloadVariant,
        OwnershipIdentity, PgBuiltInType, SamplingMethod, SamplingMethodLookup, SelectStatement,
        SemAst, TableSampleSource, TypeReference,
    },
    test_helpers::{TestParseContext, schema_layer, source_span},
};

pub(crate) fn handler(name: &FullName) -> OwnershipIdentity {
    OwnershipIdentity::with_arguments(
        ObjectKind::FUNCTION,
        name,
        &[Some(TypeReference::from_master_type_name("internal"))],
    )
}

/// Small explicit offline catalog. No real builtin schema is loaded.
pub(crate) fn context() -> TestParseContext {
    let mut context = TestParseContext::default().with_dialect(Dialect::postgres());
    context.set_get_search_path_result(&[SchemaName::from("public")]);
    for ty in [
        PgBuiltInType::int4(),
        TypeReference::from_master_type_name("float4"),
        TypeReference::from_master_type_name("float8"),
        PgBuiltInType::bool(),
        PgBuiltInType::text(),
    ] {
        context.setup_type(ty);
    }
    for target in [
        TypeReference::from_master_type_name("float4"),
        TypeReference::from_master_type_name("float8"),
    ] {
        context.set_get_implicit_cast_result(
            &PgBuiltInType::int4(),
            &target,
            Some(Cast::new(CastContext::Implicit)),
        );
        context.add_implicit_castable(&PgBuiltInType::int4(), &target);
    }
    context.setup_table(
        "sampled",
        &[
            ColumnDefinition::new(
                &Some(ColumnName::from("id")),
                Some(&PgBuiltInType::int4()),
                Some(true),
                &[],
            ),
            ColumnDefinition::new(
                &Some(ColumnName::from("label")),
                Some(&PgBuiltInType::text()),
                Some(false),
                &[],
            ),
        ],
        &source_span(),
    );
    for name in ["system", "bernoulli"] {
        let name = FullName::with_schema("pg_catalog", name);
        context.set_sampling_method(
            &name,
            &SamplingMethodLookup::found(&SamplingMethod::new(
                &handler(&name),
                &[TypeReference::from_master_type_name("float4")],
                true,
            )),
        );
    }
    let custom = FullName::with_schema("public", "custom_sample");
    context.set_sampling_method(
        &custom,
        &SamplingMethodLookup::found(&SamplingMethod::new(
            &handler(&custom),
            &[PgBuiltInType::int4(), PgBuiltInType::text()],
            false,
        )),
    );
    for (name, preserves) in [
        ("scalar507", true),
        ("aggregate507", false),
        ("set507", false),
    ] {
        let overload = OverloadVariant::new(
            &Some(PgBuiltInType::int4()),
            &vec![crate::sem::FunctionParam::new_input_param(
                &None,
                &Some(PgBuiltInType::int4()),
                &None,
            )],
            false,
            true,
        );
        let identity = if name == "aggregate507" {
            context.setup_aggregate(name, std::slice::from_ref(&overload));
            FullName::with_schema("public", name)
        } else {
            context.setup_function(name, std::slice::from_ref(&overload))
        };
        context.set_function_row_property(&identity, &overload, preserves);
        context.set_function_returns_set(&identity, &overload, name == "set507");
    }
    context
}

pub(crate) fn sources(query: &SelectStatement) -> Vec<TableSampleSource> {
    let mut collector = Samples::default();
    query.clone().walk(&mut collector).unwrap();
    collector.0
}
#[derive(Default)]
struct Samples(Vec<TableSampleSource>);
impl crate::sem::SemanticVisitorMut for Samples {
    fn table_sample(&mut self, value: &mut TableSampleSource) -> Result<(), AnalysisError> {
        self.0.push(value.clone());
        Ok(())
    }
}

/// Explicit view definitions sharing the same analyzed output contract.
pub(crate) fn with_views(mut context: TestParseContext) -> TestParseContext {
    let query = query("SELECT id,label FROM sampled", &mut context).unwrap();
    let ordinary = FullName::with_schema("public", "ordinary507");
    let view = CreateView::new(&ordinary, &query, &[], &None, false);
    context.set_get_view_impl_result(&ordinary, &Some(View::from(&view)));
    let materialized = FullName::with_schema("public", "materialized507");
    let definition = CreateTableAs::new(&materialized, &SemAst::select(&query), true);
    context.set_get_view_impl_result(&materialized, &Some(View::from(&definition)));
    context
}

/// Explicit schema layer for function-property tests; no builtin initialization.
pub(crate) fn schema_context() -> SchemaFileContext {
    let base = context().freeze();
    schema_layer(std::path::Path::new("sampling-properties.sql"), &base)
}
