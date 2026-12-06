//! Describe one schema object through the typed client.

use crate::{
    ApiArgs,
    analysis::{initialization, request_typed},
};
use ::anyhow::Context;
use ::sql_fun_client::payloads::{DescribeObjectArgs, DescribeObjectResponse, SchemaContext};
use ::sql_fun_core::{SchemaLevel, SqlFunArgs};
use std::{io::Write, process::ExitCode};

#[derive(Clone, Debug, ::clap::Args)]
pub(crate) struct DescribeObjectCommand {
    /// Exact resource ID copied from list-object.
    resource_id: String,
    /// Schema layer to initialize and inspect.
    #[arg(long, value_enum, default_value = "project")]
    schema_level: SchemaLevel,
}

impl DescribeObjectCommand {
    pub(crate) async fn execute(&self, args: &SqlFunArgs) -> Result<ExitCode, ::anyhow::Error> {
        let datasource = args.datasource().context("missing datasource selection")?;
        let init = initialization(args, datasource, self.schema_level)?;
        let mut client = ApiArgs::from_environment()?.connect().await?;
        let context: SchemaContext =
            request_typed(&mut client, "initialize_schema_context", &init).await?;
        let context_handle = context
            .context_handle()
            .as_ref()
            .context("schema initialization returned no context")?;
        let request = DescribeObjectArgs {
            context_handle: context_handle.clone(),
            resource_id: self.resource_id.clone(),
        };
        let response: DescribeObjectResponse =
            request_typed(&mut client, "describe_object", &request).await?;
        let mut output = std::io::stdout().lock();
        ::serde_json::to_writer_pretty(&mut output, &response)?;
        writeln!(output)?;
        Ok(ExitCode::SUCCESS)
    }
}
