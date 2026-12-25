use crate::InnerFunction;

use crate::{
    ConditionalQuery, FragmentExpandQueueItem, QueryFunctionForGenerate, QueryFunctionKind,
    ResultType, connectors::ConnectorSpec, cte_catalog::CteCatalogSupport, rust_syn::ItemFunction,
};
use ::sql_fun_core::{CodegenOptions, PlaceholderedSql, SqlFunMetadata};

pub(crate) fn conditional_query(options: &CodegenOptions) -> Vec<InnerFunction> {
    let metadata: SqlFunMetadata = toml::from_str(
        r#"engine = "PostgreSQL"
dialect = "postgres"
connector = "tokio-postgres""#,
    )
    .unwrap();
    let item_fn = ItemFunction::new(syn::parse_quote! {
        #[sql_fragment(choice, choice, (choice), {
            true => "select id from users",
            false => "select id from users"
        })]
        async fn conditional(client: Client, #[cond] choice: bool) -> Result<Row, QueryError> {}
    });
    let query = PlaceholderedSql::from_query("#[choice]");
    let fragments = QueryFunctionForGenerate::fragment_specs(&item_fn, &query).unwrap();
    let references = QueryFunctionForGenerate::cte_references(&item_fn, &metadata).unwrap();
    let item = FragmentExpandQueueItem::builder()
        .function_kind(QueryFunctionKind::query_one())
        .query(query)
        .fragment_specs(fragments.into())
        .item_fn(item_fn)
        .cte_references(references)
        .connector_spec(ConnectorSpec::realize(metadata.sql_dialect(), "tokio-postgres").unwrap())
        .connection(syn::parse_quote!(client))
        .result_type(ResultType {
            return_type: syn::parse_quote!(Row),
            error_type: syn::parse_quote!(QueryError),
        })
        .datasource_name("default".to_owned())
        .codegen_options(options.clone())
        .build();
    QueryFunctionForGenerate::expand_conditional_query(&metadata, item).unwrap()
}
