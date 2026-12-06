#![deny(missing_docs)]
//! sql-fun cli binary louncher
mod analysis;
mod api;
mod child_proc;
mod cli_sub_command;
mod describe_object;
mod diagnostic;
mod direct_sql;
mod docker;
mod extract;
mod highlighter_theme;
mod init;
mod list_object;
mod runnable;

use self::{describe_object::DescribeObjectCommand, list_object::ListObjectCommand};
use ::sql_fun_core::SqlFunArgs;
use std::process::ExitCode;

pub use self::{
    api::ApiArgs,
    check::CheckArgs,
    cli_sub_command::CliSubCommand,
    diagnostic::{DiagnosticRenderer, render_diagnostic},
    direct_sql::{AnalyzeArgs, TestArgs},
    extract::ExtractArgs,
    runnable::{RunnableCommand, StdStream},
};

mod check;

/// `sql-fun` Command line tools
#[derive(clap::Parser)]
pub struct SqlFunCliArgs {
    #[clap(flatten)]
    common_args: SqlFunArgs,

    #[arg(skip)]
    metadata_file_from_cli: bool,

    /// Subcommand to execute (internal or external)
    #[clap(subcommand)]
    command: Option<CliSubCommand>,

    #[arg(skip)]
    list_object: Option<ListObjectCommand>,

    #[arg(skip)]
    describe_object: Option<DescribeObjectCommand>,
}

impl SqlFunCliArgs {
    /// Parse CLI arguments while retaining explicit project-access consent.
    #[must_use]
    pub fn parse_with_sources() -> Self {
        use ::clap::{Args, Command, CommandFactory, FromArgMatches, parser::ValueSource};

        // Register the binary command without extending the public exhaustive
        // CliSubCommand enum used by library consumers.
        let list_command = ListObjectCommand::augment_args(
            Command::new("list-object").about("List objects defined in the selected schema layer"),
        );
        let describe_command = DescribeObjectCommand::augment_args(
            Command::new("describe-object").about("Describe an exact schema object"),
        );
        let mut matches = <Self as CommandFactory>::command()
            .subcommand(list_command)
            .subcommand(describe_command)
            .get_matches();
        let list_object = if matches.subcommand_name() == Some("list-object") {
            matches.remove_subcommand().map(|(_, subcommand)| {
                ListObjectCommand::from_arg_matches(&subcommand)
                    .unwrap_or_else(|error| error.exit())
            })
        } else {
            None
        };
        let describe_object = if matches.subcommand_name() == Some("describe-object") {
            matches.remove_subcommand().map(|(_, subcommand)| {
                DescribeObjectCommand::from_arg_matches(&subcommand)
                    .unwrap_or_else(|error| error.exit())
            })
        } else {
            None
        };
        let mut args = Self::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
        args.list_object = list_object;
        args.describe_object = describe_object;
        args.metadata_file_from_cli =
            matches.value_source("metadata_file") == Some(ValueSource::CommandLine);
        args
    }

    /// returns true for builtin subcommand
    #[must_use]
    pub const fn is_builtin(&self) -> bool {
        if self.list_object.is_some() || self.describe_object.is_some() {
            return true;
        }
        match &self.command {
            Some(command) => command.is_builtin(),
            None => false,
        }
    }

    /// get command
    #[must_use]
    pub const fn command(&self) -> &Option<CliSubCommand> {
        &self.command
    }
}

#[cfg(test)]
/// Test helpers for the sql-fun CLI crate.
pub mod test_helpers;

/// Runs builtin CLI subcommands
///
/// # Errors
///
/// Returns an error if executing the chosen subcommand fails.
pub async fn run_builtin(args: &SqlFunCliArgs) -> Result<ExitCode, anyhow::Error> {
    if let Some(list_object) = &args.list_object {
        return list_object.execute(&args.common_args).await;
    }
    if let Some(describe_object) = &args.describe_object {
        return describe_object.execute(&args.common_args).await;
    }
    let Some(sub_command) = args.command() else {
        eprintln!("no sub-command specified");
        return Ok(ExitCode::SUCCESS);
    };
    sub_command
        .run_builtin(&args.common_args, args.metadata_file_from_cli)
        .await
}
