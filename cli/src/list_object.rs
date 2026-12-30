//! Browse an initialized project schema through the typed client.

use crate::{
    ApiArgs,
    analysis::{initialization, request_typed},
};
use ::anyhow::Context;
use ::sql_fun_client::{
    Collection,
    payloads::{ListObjectArgs, ListObjectKind, ObjectSummary, SchemaContext},
};
use ::sql_fun_core::{SchemaLevel, SqlFunArgs};
use std::{io::Write, process::ExitCode};

/// List objects in a schema layer.
#[derive(Clone, Debug, ::clap::Args)]
pub(crate) struct ListObjectCommand {
    /// Match any of these kinds. Repeat to select several kinds.
    #[arg(long, value_parser = parse_kind)]
    kind: Vec<ListObjectKind>,
    /// Match a literal case-sensitive local-name prefix.
    #[arg(long)]
    name_prefix: Option<String>,
    /// Match a literal case-sensitive local-name substring.
    #[arg(long)]
    name_contains: Option<String>,
    /// Match an exact schema name.
    #[arg(long)]
    schema: Option<String>,
    /// Schema layer to initialize and enumerate.
    #[arg(long, value_enum, default_value = "project")]
    schema_level: SchemaLevel,
    /// Write summaries as a JSON array.
    #[arg(long)]
    json: bool,
}

fn parse_kind(value: &str) -> Result<ListObjectKind, String> {
    match value {
        "schema" => Ok(ListObjectKind::Schema),
        "table" => Ok(ListObjectKind::Table),
        "view" => Ok(ListObjectKind::View),
        "materialized-view" => Ok(ListObjectKind::MaterializedView),
        "sequence" => Ok(ListObjectKind::Sequence),
        "type" => Ok(ListObjectKind::Type),
        "index" => Ok(ListObjectKind::Index),
        "aggregate" => Ok(ListObjectKind::Aggregate),
        "language" => Ok(ListObjectKind::Language),
        "procedure" => Ok(ListObjectKind::Procedure),
        "function" => Ok(ListObjectKind::Function),
        "operator" => Ok(ListObjectKind::Operator),
        "extension" => Ok(ListObjectKind::Extension),
        "foreign-data-wrapper" => Ok(ListObjectKind::ForeignDataWrapper),
        "foreign-server" => Ok(ListObjectKind::ForeignServer),
        "access-method" => Ok(ListObjectKind::AccessMethod),
        "tablespace" => Ok(ListObjectKind::Tablespace),
        "collation" => Ok(ListObjectKind::Collation),
        "conversion" => Ok(ListObjectKind::Conversion),
        "text-search-template" => Ok(ListObjectKind::TextSearchTemplate),
        "text-search-parser" => Ok(ListObjectKind::TextSearchParser),
        "text-search-configuration" => Ok(ListObjectKind::TextSearchConfiguration),
        "text-search-dictionary" => Ok(ListObjectKind::TextSearchDictionary),
        "cast" => Ok(ListObjectKind::Cast),
        "rule" => Ok(ListObjectKind::Rule),
        "trigger" => Ok(ListObjectKind::Trigger),
        "operator-class" => Ok(ListObjectKind::OperatorClass),
        "operator-family" => Ok(ListObjectKind::OperatorFamily),
        _ => Err(format!("unsupported object kind {value:?}")),
    }
}

impl ListObjectCommand {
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
        let request = ListObjectArgs::new(
            context_handle.clone(),
            self.kind.clone(),
            self.name_prefix.clone(),
            self.name_contains.clone(),
            self.schema.clone(),
        );
        let result: Collection<ObjectSummary> =
            request_typed(&mut client, "list_object", &request).await?;
        let mut output = std::io::stdout().lock();
        if self.json {
            ::serde_json::to_writer(&mut output, result.items())?;
            writeln!(output)?;
        } else {
            for item in result.items() {
                if item.display_hint().is_empty() {
                    writeln!(output, "{}\t{}", item.qualified_name(), item.resource_id())?;
                } else {
                    writeln!(
                        output,
                        "{}\t{}\t{}",
                        item.qualified_name(),
                        item.display_hint(),
                        item.resource_id()
                    )?;
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}
