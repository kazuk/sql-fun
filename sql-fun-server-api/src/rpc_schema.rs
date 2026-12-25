use crate::{
    Collection,
    payloads::{
        AnalyzeQueryArgs, AnalyzeQueryResponse, DescribeObjectArgs, DescribeObjectResponse,
        EchoArgs, InitializeSchemaArgs, ListObjectArgs, ObjectSummary, ReadCollectionArgs,
        ReleaseCollectionArgs, ReportLintExpectationsArgs, ReportLintExpectationsResponse,
        SchemaContext, SqlToken, TokenizeSqlArgs,
    },
};
use ::typed_openrpc::RpcMethod;

pub struct DescribeObjectMethod;

impl RpcMethod for DescribeObjectMethod {
    const NAME: &'static str = "describe_object";
    const SUMMARY: &'static str = "describe the exact resource in the selected schema context";

    type Params = DescribeObjectArgs;
    type Result = DescribeObjectResponse;
}

pub struct ListObjectMethod;

impl RpcMethod for ListObjectMethod {
    const NAME: &'static str = "list_object";
    const SUMMARY: &'static str = "list objects defined in the selected schema layer";

    type Params = ListObjectArgs;
    type Result = Collection<ObjectSummary>;
}

pub struct InitializeSchemaContextMethod;

impl RpcMethod for InitializeSchemaContextMethod {
    const NAME: &'static str = "initialize_schema_context";
    const SUMMARY: &'static str = "load schema dump file for semantic analysis";

    type Params = InitializeSchemaArgs;
    type Result = SchemaContext;
}

pub struct TokenizeSqlMethod;
impl RpcMethod for TokenizeSqlMethod {
    const NAME: &'static str = "tokenize_sql";
    const SUMMARY: &'static str = "tokenize original SQL without schema analysis";
    type Params = TokenizeSqlArgs;
    type Result = Collection<SqlToken>;
}

pub struct EchoMethod;

impl RpcMethod for EchoMethod {
    const NAME: &'static str = "echo";
    const SUMMARY: &'static str = "return parameters unchanged for diagnostics";

    type Params = EchoArgs;
    type Result = EchoArgs;
}

pub struct ReadCollectionMethod;

impl RpcMethod for ReadCollectionMethod {
    const NAME: &'static str = "read_collection";
    const SUMMARY: &'static str = "read a collection";

    type Params = ReadCollectionArgs;
    type Result = Collection<serde_json::Value>;
}

pub struct ReleaseCollectionMethod;

impl RpcMethod for ReleaseCollectionMethod {
    const NAME: &'static str = "release_collection";
    const SUMMARY: &'static str = "release a collection";

    type Params = ReleaseCollectionArgs;
    type Result = ();
}

pub struct AnalyzeQueryMethod;

impl RpcMethod for AnalyzeQueryMethod {
    const NAME: &'static str = "analyze_query";
    const SUMMARY: &'static str = "analyze a query";

    type Params = AnalyzeQueryArgs;
    type Result = AnalyzeQueryResponse;
}

pub struct ReportLintExpectationsMethod;

impl RpcMethod for ReportLintExpectationsMethod {
    const NAME: &'static str = "report_lint_expectations";
    const SUMMARY: &'static str = "report current unmet lint expectations without ending analysis";
    type Params = ReportLintExpectationsArgs;
    type Result = ReportLintExpectationsResponse;
}

/// register all JSON-RPC methods
pub fn register_methods(registry: &mut typed_openrpc::Registry) {
    registry.register_method::<EchoMethod>();
    registry.register_method::<TokenizeSqlMethod>();
    registry.register_method::<InitializeSchemaContextMethod>();
    registry.register_method::<ListObjectMethod>();
    registry.register_method::<DescribeObjectMethod>();
    registry.register_method::<ReadCollectionMethod>();
    registry.register_method::<ReleaseCollectionMethod>();
    registry.register_method::<AnalyzeQueryMethod>();
    registry.register_method::<ReportLintExpectationsMethod>();
}
