#![deny(missing_docs)]
#![allow(clippy::pedantic)]
#![cfg_attr(
    test,
    allow(
        clippy::items_after_test_module,
        reason = "The repository coding guideline requires tests immediately after the implementation they cover"
    )
)]
#![doc = include_str!("lib.md")]

pub mod ast;
#[cfg(test)]
mod ast_integration_tests;
mod cache_context;
pub mod catalog_objects;
pub mod context;
mod create_access_method;
pub mod engine_specific;
mod error;
mod event_trigger;
mod identifier;
pub mod names;
mod operator_lookup;
mod parse_statements;
mod placeholdered_sql;
mod schema_dump_file;
pub mod sem;
mod sql_file;
mod sql_tokens;
#[cfg(feature = "sqlite")]
mod sqlite;
#[cfg(all(feature = "sqlite", feature = "workaround_turso_9791"))]
mod sqlite_parser;
mod stack;
pub mod syn;
pub mod test_helpers;
mod trie_map;

pub use self::{
    cache_context::CacheContext,
    parse_statements::{ParseStatementError, parse_statements},
    placeholdered_sql::PlaceholderedSqlRenderError,
    schema_dump_file::{ParseDumpFileError, ParsedSchemaDump},
    sql_file::SqlFileSnapshot,
    sql_tokens::{TokenizeSqlError, tokenize_sql},
    trie_map::TrieMap,
};
#[cfg(feature = "sqlite")]
pub use self::{sqlite::SqliteDialect, sqlite::SqliteLexer, sqlite::SqliteToken};
pub use ::sql_fun_core::{SqlFunArgs, SqlFunArgsBuilder, SqlFunArgsError};

use crate::{
    ast::{Dialect, Statement, StatementNode, TryFromWithTokens},
    context::{
        BaseParseContext, FrozenBaseContext, GetSourcePathWithSpanOpt, ParseContext,
        SchemaFileContext,
    },
    parse_statements::split_postgres_statements,
    sem::{AnalysisError, CreateSchema, DeprecatedObservations, SemAst, postgres_schema_exists},
    syn::{ListOpt, ParseResult, ScanToken},
};

use ::sql_fun_core::IVec;

use std::{io::SeekFrom, path::Path, string::String as StdString};

/// Semantic AST and parse context result
pub struct AstAndContextPair<TParseContext>(Box<SemAst>, TParseContext)
where
    TParseContext: ParseContext;

impl<TParseContext> AstAndContextPair<TParseContext>
where
    TParseContext: ParseContext,
{
    /// Explicit project lint pass over this tree using its original context.
    /// # Errors
    /// Returns traversal or diagnostic-delivery failures.
    pub fn lint_deprecated(&mut self) -> Result<DeprecatedObservations, AnalysisError> {
        self.0.lint_deprecated(&mut self.1)
    }

    /// Store an analyzed statement and its updated context.
    pub fn new(ast: SemAst, context: TParseContext) -> Self {
        Self(Box::new(ast), context)
    }

    /// Analyzed statement produced by the selected parse context.
    #[must_use]
    pub const fn ast(&self) -> &SemAst {
        &self.0
    }

    /// Consume the analysis result and continue with its updated catalog context.
    pub fn into_context(self) -> TParseContext {
        self.1
    }

    pub(crate) fn into_parts(self) -> (SemAst, TParseContext) {
        (*self.0, self.1)
    }

    pub(crate) const fn context_mut(&mut self) -> &mut TParseContext {
        &mut self.1
    }

    /// Context containing diagnostics and catalog updates from analysis.
    #[must_use]
    pub const fn context(&self) -> &TParseContext {
        &self.1
    }
}

/// dialect for PostgreSQL
pub struct PostgresDialect;

enum SnapshotKind<'a> {
    Builtin,
    Extension(ExtensionSnapshot<'a>),
    Project(Option<&'a ::sql_fun_core::LintConfigurations>),
    SharedProject(Option<&'a ::sql_fun_core::LintConfigurations>),
}

struct ExtensionSnapshot<'a> {
    search_path: &'a [names::SchemaName],
    name: &'a str,
    schema: Option<&'a str>,
    requires: &'a [String],
    create_installation_schema: bool,
}

impl PostgresDialect {
    /// parse SQL statement
    ///
    /// # Errors
    ///
    /// - [`pg_query::Error`] : syntax error
    ///
    pub fn parse(sql: &str) -> Result<ParseResult, pg_query::Error> {
        let parse_result = ::pg_query::parse(sql, ::pg_query::ParserOptions::default())?;
        Ok(ParseResult::from(parse_result.protobuf))
    }

    /// scan SQL Statement
    pub fn scan(sql: &str) -> Result<IVec<ScanToken>, pg_query::Error> {
        let scan_result = ::pg_query::scan(sql)?;
        let mut tokens = Vec::new();
        for token in scan_result.tokens {
            tokens.push(ScanToken::from(token));
        }
        Ok(tokens.into())
    }

    /// Load a schema file as an ordered layer over the supplied frozen base.
    ///
    /// Clears `content_hash` before reading, then sets the SHA-256 of the
    /// original UTF-8 file text before parsing (before psql preprocessing for
    /// PostgreSQL). The hash remains available on syntax/semantic failure;
    /// failed reads leave it unset. The file is never reopened to hash it.
    ///
    /// `args` and `metadata` explicitly select the current analysis environment.
    /// Configuration retained by `input_context` is historical only. The selected
    /// metadata dialect must match this loader.
    ///
    /// The base and its siblings remain unchanged. Successful results retain the
    /// file's semantic statements and recoverable problems; their frozen base
    /// can be passed to the next file without retaining those statements.
    ///
    /// # Errors
    ///
    /// Returns [`ParseDumpFileError`] for file, syntax, or fatal analysis failures.
    /// Earlier successfully loaded bases remain usable after a failure.
    ///
    pub fn parse_schema_file(
        dump_file: &Path,
        input_context: &FrozenBaseContext,
        content_hash: &mut Option<String>,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        *content_hash = None;
        let snapshot = SqlFileSnapshot::read(dump_file)?;
        *content_hash = Some(snapshot.content_hash().to_owned());
        Self::parse_schema_snapshot(&snapshot, input_context, args, metadata)
    }
}

#[cfg(test)]
mod test_schema_content_hash {
    use crate::{
        PostgresDialect, ast::Dialect, context::BaseParseContext, test_helpers,
        test_helpers::TestParseContext,
    };

    use ::sql_fun_core::Hasher;

    #[rstest::rstest]
    #[case::success("CREATE TABLE hash_test (id INTEGER);", true)]
    #[case::syntax_error("CREATE TABLE broken (id", false)]
    #[case::psql(
        "\\restrict token\r\nCREATE TABLE hash_test (id INTEGER);\r\n\\unrestrict token\n",
        true
    )]
    fn hashes_original_text_before_analysis(#[case] sql: &str, #[case] succeeds: bool) {
        let file = test_helpers::schema_file(sql);
        let base = test_helpers::base_with_public_schema(Dialect::postgres());
        let mut hash = Some("previous output".to_owned());
        let result = {
            let analysis_base = &base;
            let environment = TestParseContext::default().with_dialect(Dialect::postgres());
            PostgresDialect::parse_schema_file(
                file.path(),
                analysis_base,
                &mut hash,
                BaseParseContext::get_args(&environment),
                BaseParseContext::metadata(&environment),
            )
        };
        assert_eq!(result.is_ok(), succeeds, "{result:?}");
        assert_eq!(hash, Some(Hasher::hash_file(file.path()).unwrap()));
    }

    #[test]
    fn failed_read_clears_previous_hash() {
        let directory = ::tempfile::tempdir().unwrap();
        let base = test_helpers::base_with_public_schema(Dialect::postgres());
        let mut hash = Some("previous output".to_owned());
        let error = {
            let analysis_base = &base;
            let environment = TestParseContext::default().with_dialect(Dialect::postgres());
            PostgresDialect::parse_schema_file(
                &directory.path().join("missing.sql"),
                analysis_base,
                &mut hash,
                BaseParseContext::get_args(&environment),
                BaseParseContext::metadata(&environment),
            )
        }
        .unwrap_err();
        assert!(error.is_io());
        assert!(hash.is_none());
    }
}

impl PostgresDialect {
    /// Analyze exactly the previously read snapshot, without reopening its file.
    /// The supplied args and selected metadata configure this analysis independently
    /// of the frozen catalog; metadata must select this loader's dialect.
    ///
    /// # Errors
    /// Returns syntax or fatal semantic analysis failures.
    pub fn parse_schema_snapshot(
        snapshot: &SqlFileSnapshot,
        input_context: &FrozenBaseContext,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        Self::parse_schema_text(
            snapshot.postgres_text(),
            snapshot.path(),
            input_context,
            args,
            metadata,
            SnapshotKind::Project(None),
        )
    }

    /// Analyze the project dump with the supplied project lint configuration.
    ///
    /// # Errors
    /// Returns syntax or fatal semantic analysis failures.
    pub fn parse_schema_snapshot_with_lint_configuration(
        snapshot: &SqlFileSnapshot,
        input_context: &FrozenBaseContext,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
        configuration: &::sql_fun_core::LintConfigurations,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        Self::parse_schema_text(
            snapshot.postgres_text(),
            snapshot.path(),
            input_context,
            args,
            metadata,
            SnapshotKind::Project(Some(configuration)),
        )
    }

    /// Analyze a shared dump with operation-specific metadata. The published
    /// layer inherits its parent's database-independent metadata.
    ///
    /// # Errors
    /// Returns syntax or fatal semantic analysis failures.
    pub fn parse_shared_schema_snapshot(
        snapshot: &SqlFileSnapshot,
        input_context: &FrozenBaseContext,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
        configuration: Option<&::sql_fun_core::LintConfigurations>,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        Self::parse_schema_text(
            snapshot.postgres_text(),
            snapshot.path(),
            input_context,
            args,
            metadata,
            SnapshotKind::SharedProject(configuration),
        )
    }

    /// Replay an extracted PostgreSQL builtin schema snapshot.
    ///
    /// Builtin catalog declarations can contain PostgreSQL-owned row type names
    /// such as those of internal information schema views.
    ///
    /// # Errors
    /// Returns syntax or fatal semantic analysis failures.
    pub fn parse_builtin_schema_snapshot(
        snapshot: &SqlFileSnapshot,
        input_context: &FrozenBaseContext,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        Self::parse_schema_text(
            snapshot.postgres_text(),
            snapshot.path(),
            input_context,
            args,
            metadata,
            SnapshotKind::Builtin,
        )
    }

    /// Analyze prepared extension SQL under its installation search path.
    /// The extension tuple carries its name, installation schema and required
    /// extension names. On initial installation, a schema forced by the control
    /// file can be created before the script runs.
    ///
    /// # Errors
    /// Returns syntax or fatal semantic analysis failures.
    pub fn parse_extension_snapshot(
        snapshot: &SqlFileSnapshot,
        input_context: &FrozenBaseContext,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
        search_path: &[names::SchemaName],
        (extension, schema, requires): (&str, Option<&str>, &[String]),
        create_installation_schema: bool,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        Self::parse_schema_text(
            snapshot.text().to_owned(),
            snapshot.path(),
            input_context,
            args,
            metadata,
            SnapshotKind::Extension(ExtensionSnapshot {
                search_path,
                name: extension,
                schema,
                requires,
                create_installation_schema,
            }),
        )
    }

    fn parse_schema_text(
        sql_statements: StdString,
        dump_file: &Path,
        input_context: &FrozenBaseContext,
        args: &::sql_fun_core::SqlFunArgs,
        metadata: &::sql_fun_core::SqlFunMetadata,
        kind: SnapshotKind<'_>,
    ) -> Result<ParsedSchemaDump, ParseDumpFileError> {
        let statements = split_postgres_statements(&sql_statements)?;
        let mut context = if matches!(kind, SnapshotKind::SharedProject(_)) {
            let mut project =
                SchemaFileContext::new(dump_file, input_context, args, input_context.metadata());
            project.set_project_metadata(metadata);
            let search_path = args
                .postgres_search_path(metadata)
                .map_err(AnalysisError::from)?;
            let path: Vec<_> = search_path
                .iter()
                .map(|name| names::SchemaName::from(name))
                .collect();
            project.set_search_path(&path);
            project
        } else {
            SchemaFileContext::new(dump_file, input_context, args, metadata)
        };
        AnalysisError::check_dialect(Dialect::postgres(), context.dialect())?;
        match kind {
            SnapshotKind::Builtin => {
                context.enter_builtin_snapshot();
                context.set_search_path(&[names::SchemaName::from("pg_catalog")]);
            }
            SnapshotKind::Extension(extension) => {
                if extension.create_installation_schema
                    && let Some(schema) = extension.schema
                    && !postgres_schema_exists(&context, schema)
                {
                    context = context.apply_create_schema(&CreateSchema::new(schema, &[]))?;
                }
                context.enter_extension_script(extension.name, extension.schema);
                context.register_extension_requirements(extension.name, extension.requires)?;
                context.set_search_path(extension.search_path);
            }
            SnapshotKind::Project(configuration) | SnapshotKind::SharedProject(configuration) => {
                if let Some(configuration) = configuration {
                    context.set_lint_configuration(configuration);
                }
            }
        }
        let mut sem_results = Vec::new();
        for statement in statements {
            context.set_statement_span(StringSpan::from_str_in_str(&sql_statements, statement));
            context.set_diagnostic_source(statement);
            let syn = Self::parse(statement)?;
            let tokens = Self::scan(statement)?;
            let Some(_) = context.get_source_path_with_span() else {
                AnalysisError::raise_unexpected_none("context get_source_path_with_span")?;
                AnalysisError::never();
            };
            let node =
                StatementNode::try_from_with_tokens(&syn.get_stmts().get(0).get_stmt(), &tokens)?;
            let statement = Statement::from_node(
                node,
                Dialect::postgres(),
                StringSpan::new(0, statement.len()),
            );
            let (sem, rcontext) =
                SemAst::from_ast(&statement, context, &mut CacheContext::new())?.into_parts();
            sem_results.push(sem);
            context = rcontext;
        }
        Ok(context.into_parsed(sem_results))
    }
}

#[cfg(test)]
mod test_extension_function_attributes {
    use crate::{
        PostgresDialect, SqlFileSnapshot,
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, OwnershipInfoRead, ParseContext, ViewInfoRead,
        },
        names::{FullName, SchemaName},
        sem::{FunctionVolatility, OwnershipIdentity, ParallelSafety, PgBuiltInType},
        test_helpers::{ownership_context, schema_file},
    };

    // Exercise the real extension loader, including its search path and the
    // catalog visible to the next statement in the prepared script.
    #[test]
    fn prepared_script_alters_function_and_continues() -> testresult::TestResult {
        let environment = ownership_context();
        let input = ownership_context().freeze();
        let file = schema_file(
            "CREATE FUNCTION extension_probe() RETURNS integer LANGUAGE sql VOLATILE PARALLEL UNSAFE AS 'SELECT 1';
             CREATE FUNCTION extension_probe(integer) RETURNS integer
             LANGUAGE sql STABLE PARALLEL SAFE AS 'SELECT 2';\n
             ALTER FUNCTION extension_probe() STABLE PARALLEL SAFE;
             ALTER FUNCTION extension_probe(integer) VOLATILE PARALLEL UNSAFE;\n
             CREATE VIEW extension_result AS SELECT extension_probe() AS value;",
        );
        let snapshot = SqlFileSnapshot::read(file.path())?;
        let parsed = PostgresDialect::parse_extension_snapshot(
            &snapshot,
            &input,
            environment.get_args(),
            environment.metadata(),
            &[SchemaName::from("public")],
            ("parallel_probe", Some("public"), &[]),
            false,
        )?;
        assert!(parsed.problems().is_empty(), "{:?}", parsed.problems());
        let catalog = parsed.base_context();
        let function = FullName::with_schema("public", "extension_probe");
        let identity = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &function, &[]);
        let definition = catalog.exact_routine_definition(&identity).unwrap();
        assert_eq!(definition.parallel_safety(), Some(ParallelSafety::Safe));
        assert_eq!(definition.volatility(), Some(FunctionVolatility::Stable));

        let integer_identity = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &function,
            &[Some(PgBuiltInType::int4())],
        );
        let integer_definition = catalog.exact_routine_definition(&integer_identity).unwrap();
        assert_eq!(
            integer_definition.parallel_safety(),
            Some(ParallelSafety::Unsafe)
        );
        assert_eq!(
            integer_definition.volatility(),
            Some(FunctionVolatility::Volatile)
        );
        assert_eq!(
            catalog.extension_membership(&identity),
            Some("parallel_probe")
        );
        assert_eq!(
            definition.parallel_changes()[0]
                .source()
                .unwrap()
                .source_path(),
            file.path()
        );
        assert!(
            catalog
                .get_view_impl(&FullName::with_schema("public", "extension_result"))
                .is_some()
        );
        Ok(())
    }
}

// TODO(msrv >= 1.98): replace with str::substr_range
fn offset_in_string(haystack: &StdString, needle: &str) -> Option<usize> {
    let base = haystack.as_ptr() as usize;
    let ptr = needle.as_ptr() as usize;

    if ptr >= base && ptr <= base + haystack.len() {
        Some(ptr - base)
    } else {
        None // needle not in haystack
    }
}

///  offset and length for SQL statement
#[derive(
    Debug, Clone, Copy, Default, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct StringSpan {
    offset: usize,
    len: usize,
}

impl StringSpan {
    /// Byte offset retained when this span was created.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// create a new instance
    pub const fn new(offset: usize, len: usize) -> Self {
        Self { offset, len }
    }

    /// get span text from source
    pub fn get_from<'a>(&self, source: &'a str) -> Option<&'a str> {
        if source.len() < self.offset + self.len {
            None
        } else {
            Some(&source[self.offset..][..self.len])
        }
    }

    /// get content span
    ///
    /// # Panics
    ///
    /// content not in container range
    #[must_use]
    pub fn from_str_in_str(container: &StdString, content: &str) -> Self {
        // TODO(msrv >= 1.98): replace with str::substr_range
        let offset = offset_in_string(container, content).expect("content in container");
        let len = content.len();
        Self { offset, len }
    }

    /// seek position for this string span
    pub const fn seek_pos(&self) -> SeekFrom {
        SeekFrom::Start(self.offset as u64)
    }

    /// get length of this span
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Return true when len equals 0
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    const fn from_scan_token(tok: &ScanToken) -> Self {
        Self {
            offset: tok.get_start() as usize,
            len: (tok.get_end() - tok.get_start()) as usize,
        }
    }

    /// get end position
    pub const fn end_pos(&self) -> usize {
        self.offset + self.len
    }

    /// merge two span
    pub fn extend(&mut self, other: &Self) {
        self.offset = std::cmp::min(self.offset, other.offset);
        self.len = std::cmp::max(self.end_pos(), other.end_pos()) - self.offset;
    }
}

#[cfg(test)]
mod tests {

    use crate::{
        PostgresDialect,
        syn::{ListOpt, Opt},
    };

    use ::testresult::TestResult;

    #[ctor::ctor(unsafe)]
    fn init_tracing() {
        use ::tracing_subscriber::{
            EnvFilter,
            fmt::format::{FmtSpan, debug_fn},
        };

        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("debug"));

        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .with_span_events(FmtSpan::ACTIVE)
            .fmt_fields(debug_fn(|writer, field, value| {
                if field.name() == "message" {
                    write!(writer, "{value:?}")
                } else {
                    Ok(())
                }
            }))
            .try_init();
    }

    #[test]
    fn test_parse_simple_query() -> TestResult {
        let result = PostgresDialect::parse("select * from users where id=0")?;
        let Some(relname) = result
            .get_stmts()
            .get(0)
            .get_stmt()
            .as_select_stmt()
            .get_from_clause()
            .get(0)
            .as_range_var()
            .get_relname()
        else {
            panic!("select relname failed returns None")
        };

        assert_eq!(&relname, "users");

        Ok(())
    }

    #[test]
    fn test_create_composite_type() -> TestResult {
        let result = PostgresDialect::parse("CREATE TYPE compfoo AS (f1 int, f2 text);")?;
        let stmt = result.get_stmts().get(0).get_stmt();

        let Some(ct) = stmt.as_composite_type_stmt().as_inner() else {
            eprintln!("{stmt:?}");
            panic!();
        };

        eprintln!("{ct:?}");
        Ok(())
    }

    #[test]
    fn test_create_range_type() -> TestResult {
        let result = PostgresDialect::parse(
            "CREATE TYPE float8_range AS RANGE (subtype = float8, subtype_diff = float8mi);",
        )?;
        let stmt = result.get_stmts().get(0).get_stmt();

        let Some(ct) = stmt.as_create_range_stmt().as_inner() else {
            eprintln!("{stmt:?}");
            panic!();
        };

        eprintln!("{ct:?}");
        Ok(())
    }

    #[test]
    fn test_create_base_type() -> TestResult {
        let result = PostgresDialect::parse(
            "CREATE TYPE box (
    INTERNALLENGTH = 16,
    INPUT = my_box_in_function,
    OUTPUT = my_box_out_function
);",
        )?;
        let stmt = result.get_stmts().get(0).get_stmt();

        let Some(ct) = stmt.as_define_stmt().as_inner() else {
            eprintln!("{stmt:?}");
            panic!();
        };

        eprintln!("{ct:?}");
        Ok(())
    }

    // Removed the AdventureWorks schema test; restore from 81568731f391becc60f90cbeac057ddd96c0baa6.
}
