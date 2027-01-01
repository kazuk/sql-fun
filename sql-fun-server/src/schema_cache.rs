mod extension_script;
#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use self::test_helpers::SchemaProject;

use crate::file_hash_cache::ReadToken;

use crate::{cache::Cache, file_hash_cache::FileHashCache};
use ::sql_fun_core::{
    Hasher, PostgresEngineVersion, ScheduledExtensionScript, SqlDialect, SqlFunArgs, SqlFunMetadata,
};
use ::sql_fun_sqlast::{
    ParseDumpFileError, PostgresDialect, SqlFileSnapshot,
    context::{BaseContext, FrozenBaseContext},
    names::SchemaName,
    sem::{AnalysisProblem, postgres_schema_exists},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Hierarchical SHA-256 identity of a frozen schema, independent of session authority.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SchemaContextKey(String);

impl SchemaContextKey {
    fn root(
        version: &PostgresEngineVersion,
        search_path: &[String],
        roles: Option<&::sql_fun_core::RoleInventory>,
    ) -> Self {
        let mut hasher = Hasher::new();
        hasher.append_str(&SqlDialect::PostgreSQL.to_string());
        hasher.append_str(&version.to_string());
        hasher
            .append_str(&::serde_json::to_string(search_path).expect("string array serialization"));
        if let Some(roles) = roles {
            hasher
                .append_str(&::serde_json::to_string(roles).expect("role inventory serialization"));
        }
        Self(hasher.finish())
    }

    fn layer(&self, hash: &str, path: &Path) -> Result<Self, SchemaLoadError> {
        let Some(path) = path.to_str() else {
            return Err(SchemaLoadError::invalid(
                "canonical schema path is not UTF-8",
            ));
        };
        let mut hasher = Hasher::new();
        hasher.append_str(&self.0);
        hasher.append_str(hash);
        hasher.append_str(path);
        Ok(Self(hasher.finish()))
    }

    /// Lowercase hexadecimal SHA-256.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Ordered recoverable diagnostics belonging to one explicitly loaded layer.
#[derive(Debug)]
pub struct LayerDiagnostics {
    path: PathBuf,
    problems: Vec<AnalysisProblem>,
    presentations: Vec<Option<::sql_fun_core::DiagnosticPresentation>>,
}

impl LayerDiagnostics {
    /// Canonical file whose analysis produced these diagnostics.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Statement source and structured data retained for each diagnostic.
    #[must_use]
    pub fn diagnostic_presentations(&self) -> &[Option<::sql_fun_core::DiagnosticPresentation>] {
        &self.presentations
    }
    /// Recoverable problems in original analysis order.
    #[must_use]
    pub fn problems(&self) -> &[AnalysisProblem] {
        &self.problems
    }
}

/// A successful immutable analysis, including all prefix diagnostics.
#[derive(Debug)]
pub struct CachedSchemaAnalysis {
    base: FrozenBaseContext,
    diagnostics: Vec<Arc<LayerDiagnostics>>,
}

impl CachedSchemaAnalysis {
    /// Shared catalog; semantic analysis never requires a cache lock.
    #[must_use]
    pub const fn base_context(&self) -> &FrozenBaseContext {
        &self.base
    }
    /// Layer diagnostics in loading order, unchanged on a cache hit.
    #[must_use]
    pub fn diagnostics(&self) -> &[Arc<LayerDiagnostics>] {
        &self.diagnostics
    }
}

#[derive(Debug)]
struct CacheableSchemaError(String);

impl CacheableSchemaError {
    fn classify(error: &ParseDumpFileError) -> Result<Self, SchemaLoadError> {
        if error.is_io() {
            Err(SchemaLoadError::source(error))
        } else {
            Ok(Self(error.to_string()))
        }
    }
}

type Outcome = Arc<Result<Arc<CachedSchemaAnalysis>, CacheableSchemaError>>;

#[derive(Clone)]
struct LoadedLayer {
    key: SchemaContextKey,
    hash: Option<String>,
    outcome: Outcome,
}

pub(crate) struct ProjectDumpLints<'a> {
    configuration: &'a ::sql_fun_core::LintConfigurations,
    warnings: &'a mut Vec<::sql_fun_server_api::payloads::AnalysisProbrem>,
}

impl<'a> ProjectDumpLints<'a> {
    pub(crate) const fn new(
        configuration: &'a ::sql_fun_core::LintConfigurations,
        warnings: &'a mut Vec<::sql_fun_server_api::payloads::AnalysisProbrem>,
    ) -> Self {
        Self {
            configuration,
            warnings,
        }
    }
}

enum FileLayer<'a> {
    Builtin,
    Extension,
    Project(Option<ProjectDumpLints<'a>>),
}

struct DumpWarningObserver {
    configuration: ::sql_fun_core::LintConfigurations,
    sender: ::tokio::sync::oneshot::Sender<Vec<::sql_fun_server_api::payloads::AnalysisProbrem>>,
}

impl DumpWarningObserver {
    fn parse(
        self,
        snapshot: &SqlFileSnapshot,
        base: &FrozenBaseContext,
        args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
    ) -> Result<::sql_fun_sqlast::ParsedSchemaDump, ParseDumpFileError> {
        use ::sql_fun_server_api::payloads::{AnalysisProbrem, DiagnosticSeverity};
        let parsed = PostgresDialect::parse_shared_schema_snapshot(
            snapshot,
            base,
            args,
            metadata,
            Some(&self.configuration),
        );
        let mut warnings = Vec::new();
        if let Ok(dump) = &parsed {
            for (problem, presentation) in
                dump.problems().iter().zip(dump.diagnostic_presentations())
            {
                if matches!(problem, AnalysisProblem::Lint(_)) {
                    warnings.push(
                        AnalysisProbrem::new(
                            problem.code(),
                            DiagnosticSeverity::from(problem.severity()),
                            snapshot.path(),
                            None,
                        )
                        .with_presentation(presentation.as_ref()),
                    );
                }
            }
        }
        let _ = self.sender.send(warnings);
        parsed
    }
}

/// An initialization failure or request-specific content mismatch.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct SchemaLoadError {
    message: String,
}

impl SchemaLoadError {
    fn invalid(message: &str) -> Self {
        Self {
            message: message.to_owned(),
        }
    }
    pub(crate) fn source(error: &impl std::fmt::Display) -> Self {
        Self::invalid(&error.to_string())
    }
    fn mismatch(expected: &str, actual: &str) -> Self {
        Self::invalid(&format!(
            "schema dump changed: expected {expected}, actual {actual}; retry with the current file hash"
        ))
    }
}

/// Explicit datasource input; creation does not discover or open project files.
///
/// The caller resolves the requested datasource in its explicitly selected
/// metadata. Extension files are supplied in the caller's chosen order.
pub struct SchemaSelection {
    database_name: Option<String>,
    version: PostgresEngineVersion,
    search_path: Vec<String>,
    roles: Option<::sql_fun_core::RoleInventory>,
    extensions: Vec<PathBuf>,
    extension_scripts: Vec<ScheduledExtensionScript>,
    extension_install_owner: String,
    dump: Option<PathBuf>,
    expected_hash: Option<String>,
    level: ::sql_fun_core::SchemaLevel,
}

impl SchemaSelection {
    /// Validate a selected datasource and all inputs before any schema load.
    ///
    /// # Errors
    /// Rejects missing/unknown datasource, unsupported dialect, invalid engine
    /// configuration, and missing or malformed expected content hashes.
    pub fn new(
        datasource: &str,
        args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
        extensions: &[PathBuf],
        dump: &Path,
        expected_hash: &str,
    ) -> Result<Self, SchemaLoadError> {
        Self::for_level(
            datasource,
            args,
            metadata,
            extensions,
            Some(dump),
            Some(expected_hash),
            ::sql_fun_core::SchemaLevel::project(),
        )
    }

    /// Validate only inputs required by an explicitly requested schema prefix.
    ///
    /// # Errors
    /// Rejects invalid datasource/engine configuration and missing project inputs.
    pub fn for_level(
        datasource: &str,
        args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
        extensions: &[PathBuf],
        dump: Option<&Path>,
        expected_hash: Option<&str>,
        level: ::sql_fun_core::SchemaLevel,
    ) -> Result<Self, SchemaLoadError> {
        if datasource.is_empty() || datasource != metadata.name() {
            return Err(SchemaLoadError::invalid(
                "missing or unknown selected datasource",
            ));
        }
        if metadata.sql_dialect() != SqlDialect::PostgreSQL {
            return Err(SchemaLoadError::invalid(
                "schema cache initialization currently supports PostgreSQL",
            ));
        }
        if level.includes_project()
            && (dump.is_none_or(|path| path.as_os_str().is_empty()) || expected_hash.is_none())
        {
            return Err(SchemaLoadError::invalid(
                "project requires schema_dump and expected_hash",
            ));
        }
        if level.includes_project()
            && expected_hash.is_some_and(|expected_hash| {
                expected_hash.len() != 64
                    || !expected_hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err(SchemaLoadError::invalid(
                "expected_hash must be a lowercase hexadecimal SHA-256",
            ));
        }
        Ok(Self {
            version: args
                .postgres_version(metadata)
                .map_err(|e| SchemaLoadError::source(&e))?,
            search_path: args
                .postgres_search_path(metadata)
                .map_err(|e| SchemaLoadError::source(&e))?,
            roles: metadata.roles().cloned(),
            database_name: metadata.database_name().map(str::to_owned),
            extensions: extensions.to_vec(),
            extension_scripts: Vec::new(),
            extension_install_owner: metadata.extension_install_owner().to_owned(),
            dump: dump.map(Path::to_path_buf),
            expected_hash: expected_hash.map(str::to_owned),
            level,
        })
    }
    pub(crate) fn set_extension_scripts(&mut self, scripts: Vec<ScheduledExtensionScript>) {
        self.extension_scripts = scripts;
    }
}

/// Independently owned result ready for a session to register.
pub struct InitializedSchema {
    key: SchemaContextKey,
    actual_hash: Option<String>,
    search_path: Vec<SchemaName>,
    analysis: Arc<CachedSchemaAnalysis>,
}

impl InitializedSchema {
    /// Whether initialization explicitly loaded the selected application schema dump.
    #[must_use]
    pub(crate) const fn has_project_schema(&self) -> bool {
        self.actual_hash.is_some()
    }

    /// Cache identity, not a session handle.
    #[must_use]
    pub const fn key(&self) -> &SchemaContextKey {
        &self.key
    }
    /// Hash of the original application dump contents.
    #[must_use]
    pub fn actual_hash(&self) -> Option<&str> {
        self.actual_hash.as_deref()
    }
    /// Frozen analysis and its unchanged analysis-time metadata and arguments.
    ///
    /// Query consumers create their own mutable context over this frozen view.
    #[must_use]
    pub fn base_context(&self) -> &FrozenBaseContext {
        &self.analysis.base
    }
    pub(crate) fn search_path(&self) -> &[SchemaName] {
        &self.search_path
    }

    /// Successful shared analysis retained independently of the service.
    #[must_use]
    pub fn analysis(&self) -> &CachedSchemaAnalysis {
        self.analysis.as_ref()
    }
}

/// Server-lifetime schema cache for one explicitly selected builtin installation.
///
/// Extracted builtin JSON masters are fixed for the service lifetime; restart
/// after re-extracting them. Builtin schema.sql uses the ordinary watched file layer.
/// A fixed installation prevents identical root keys aliasing different catalogs.
/// File layers are watched and identified by their original content hashes.
/// No contexts are evicted. Keep an Arc to this service in the server/session host.
pub struct SchemaCacheService {
    home: PathBuf,
    hashes: Arc<FileHashCache>,
    known_paths: Mutex<HashMap<PathBuf, PathBuf>>,
    roots: Cache<SchemaContextKey, LoadedLayer, SchemaLoadError>,
    layers: Arc<Cache<SchemaContextKey, Outcome, SchemaLoadError>>,
    inflight: Cache<LayerLoadKey, LoadedLayer, SchemaLoadError>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayerLoadKey {
    parent: SchemaContextKey,
    path: PathBuf,
    generation: u64,
    observed_hash: String,
}

impl SchemaCacheService {
    /// Create a service scoped to the explicit builtin installation.
    ///
    /// # Errors
    /// Rejects unavailable installation paths. Does not read project metadata.
    pub fn new(home: &Path) -> Result<Self, SchemaLoadError> {
        Ok(Self {
            home: home
                .canonicalize()
                .map_err(|e| SchemaLoadError::source(&e))?,
            hashes: Arc::new(FileHashCache::new()),
            known_paths: Mutex::new(HashMap::new()),
            roots: Cache::new(true),
            layers: Arc::new(Cache::new(true)),
            inflight: Cache::new(false),
        })
    }

    pub(crate) fn require_installation(&self, home: &Path) -> Result<(), SchemaLoadError> {
        if home == self.home {
            Ok(())
        } else {
            Err(SchemaLoadError::invalid(
                "server builtin installation already selected; restart to select another installation",
            ))
        }
    }

    /// Load explicit builtin/extension/application layers and validate the request.
    ///
    /// An expected-hash cache hit returns the retained historical schema without
    /// reading the dump. On a miss, actual-content outcomes are published before
    /// expected-hash validation.
    /// Cancellation drops only this caller's receiver, never the server-owned load.
    ///
    /// # Panics
    /// Panics on a loader panic or violated cache invariant. The server
    /// executable aborts the process under its temporary fail-fast policy.
    ///
    /// # Errors
    /// Returns file/configuration errors, deterministic SQL errors, or a
    /// request-level expected/actual mismatch. I/O errors are never retained.
    pub async fn initialize(
        &self,
        selection: &SchemaSelection,
    ) -> Result<InitializedSchema, SchemaLoadError> {
        self.initialize_with_lints(selection, None).await
    }

    pub(crate) async fn initialize_with_lints(
        &self,
        selection: &SchemaSelection,
        lint: Option<ProjectDumpLints<'_>>,
    ) -> Result<InitializedSchema, SchemaLoadError> {
        let (args, metadata) = Self::schema_environment(
            &self.home,
            &selection.version,
            &selection.search_path,
            selection.roles.as_ref(),
        )?;
        let search_path: Vec<_> = selection
            .search_path
            .iter()
            .map(|name| SchemaName::from(name))
            .collect();
        let mut layer = self.selected_root(selection).await?;
        if !selection.level.includes_default() {
            return Self::prefix(layer, search_path);
        }
        let builtin_sql = selection
            .version
            .definition_base_path(&self.home)
            .join("schema.sql");
        layer = self
            .load_layer(
                &layer,
                &builtin_sql,
                None,
                &args,
                &metadata,
                FileLayer::Builtin,
            )
            .await?;
        Self::successful(&layer.outcome)?;
        if !selection.level.includes_extensions() {
            return Self::prefix(layer, search_path);
        }
        layer = self
            .load_extensions(layer, selection, &args, &metadata)
            .await?;
        if !selection.level.includes_project() {
            return Self::prefix(layer, search_path);
        }
        let metadata = if let Some(database) = selection.database_name.as_deref() {
            Self::schema_metadata(
                &selection.version,
                &selection.search_path,
                selection.roles.as_ref(),
                Some(database),
            )?
        } else {
            metadata
        };
        let dump = selection.dump.as_deref().expect("validated project dump");
        let expected_hash = selection
            .expected_hash
            .as_deref()
            .expect("validated project hash");
        layer = self
            .load_layer(
                &layer,
                dump,
                Some(expected_hash),
                &args,
                &metadata,
                FileLayer::Project(lint),
            )
            .await?;
        // Mismatch takes precedence even over deterministic SQL failure, after publication.
        let actual_hash = layer
            .hash
            .expect("application file layer has a content hash");
        if actual_hash != expected_hash {
            return Err(SchemaLoadError::mismatch(expected_hash, &actual_hash));
        }
        let analysis = Arc::clone(Self::successful(&layer.outcome)?);
        Ok(InitializedSchema {
            key: layer.key,
            actual_hash: Some(actual_hash),
            search_path,
            analysis,
        })
    }

    async fn selected_root(
        &self,
        selection: &SchemaSelection,
    ) -> Result<LoadedLayer, SchemaLoadError> {
        let root_key = SchemaContextKey::root(
            &selection.version,
            &selection.search_path,
            selection.roles.as_ref(),
        );
        let home = self.home.clone();
        let version = selection.version.clone();
        let search_path = selection.search_path.clone();
        let roles = selection.roles.clone();
        let key = root_key.clone();
        self.roots
            .load(&root_key, move || async move {
                ::tokio::task::spawn_blocking(move || {
                    Self::load_root(&home, &version, &search_path, roles.as_ref(), &key)
                })
                .await
                .expect("builtin loader panicked")
            })
            .await
    }

    fn prefix(
        layer: LoadedLayer,
        search_path: Vec<SchemaName>,
    ) -> Result<InitializedSchema, SchemaLoadError> {
        let analysis = Arc::clone(Self::successful(&layer.outcome)?);
        Ok(InitializedSchema {
            key: layer.key,
            actual_hash: None,
            search_path,
            analysis,
        })
    }

    fn successful(outcome: &Outcome) -> Result<&Arc<CachedSchemaAnalysis>, SchemaLoadError> {
        outcome
            .as_ref()
            .as_ref()
            .map_err(|error| SchemaLoadError::source(&error.0))
    }

    fn schema_metadata(
        version: &PostgresEngineVersion,
        search_path: &[String],
        roles: Option<&::sql_fun_core::RoleInventory>,
        database_name: Option<&str>,
    ) -> Result<SqlFunMetadata, SchemaLoadError> {
        ::serde_json::from_value(::serde_json::json!({
            "engine": "PostgreSQL", "dialect": "postgres", "version": version.to_string(),
            "search_path": search_path, "roles": roles, "database-name": database_name,
        }))
        .map_err(|e| SchemaLoadError::source(&e))
    }

    fn schema_environment(
        home: &Path,
        version: &PostgresEngineVersion,
        search_path: &[String],
        roles: Option<&::sql_fun_core::RoleInventory>,
    ) -> Result<(SqlFunArgs, SqlFunMetadata), SchemaLoadError> {
        // Shared layers never retain the project database name.
        let metadata = Self::schema_metadata(version, search_path, roles, None)?;
        let args = SqlFunArgs::builder(&HashMap::new())
            .map_err(|e| SchemaLoadError::source(&e))?
            .sql_fun_home(home)
            .postgres_version(version.clone())
            .postgres_search_path(search_path.to_vec())
            .term_color(::sql_fun_core::TerminalColor::Never)
            .build()
            .map_err(|e| SchemaLoadError::source(&e))?;
        Ok((args, metadata))
    }

    fn load_root(
        home: &Path,
        version: &PostgresEngineVersion,
        search_path: &[String],
        roles: Option<&::sql_fun_core::RoleInventory>,
        key: &SchemaContextKey,
    ) -> Result<LoadedLayer, SchemaLoadError> {
        let (args, metadata) = Self::schema_environment(home, version, search_path, roles)?;
        let base = BaseContext::new(&args, &metadata).map_err(|e| SchemaLoadError::source(&e))?;
        Ok(LoadedLayer {
            key: key.clone(),
            hash: None,
            outcome: Arc::new(Ok(Arc::new(CachedSchemaAnalysis {
                base: base.into(),
                diagnostics: Vec::new(),
            }))),
        })
    }

    fn outcome(
        parsed: Result<::sql_fun_sqlast::ParsedSchemaDump, ParseDumpFileError>,
        path: &Path,
        prefix: &[Arc<LayerDiagnostics>],
    ) -> Result<Outcome, SchemaLoadError> {
        let result = match parsed {
            Ok(parsed) => {
                let mut diagnostics = prefix.to_vec();
                let (problems, presentations) = parsed
                    .problems()
                    .iter()
                    .zip(parsed.diagnostic_presentations())
                    .filter(|(problem, _)| !matches!(problem, AnalysisProblem::Lint(_)))
                    .map(|(problem, presentation)| (problem.clone(), presentation.clone()))
                    .unzip();
                diagnostics.push(Arc::new(LayerDiagnostics {
                    path: path.to_path_buf(),
                    problems,
                    presentations,
                }));
                Ok(Arc::new(CachedSchemaAnalysis {
                    base: parsed.base_context().clone(),
                    diagnostics,
                }))
            }
            Err(error) => Err(CacheableSchemaError::classify(&error)?),
        };
        Ok(Arc::new(result))
    }

    async fn load_extensions(
        &self,
        mut layer: LoadedLayer,
        selection: &SchemaSelection,
        args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
    ) -> Result<LoadedLayer, SchemaLoadError> {
        for extension in &selection.extensions {
            layer = self
                .load_layer(
                    &layer,
                    extension,
                    None,
                    args,
                    metadata,
                    FileLayer::Extension,
                )
                .await?;
            Self::successful(&layer.outcome)?;
        }
        let mut extension_schemas = HashMap::new();
        for step in &selection.extension_scripts {
            let script = step.script();
            let schema = if !step.is_installation() {
                extension_schemas.get(script.name()).map(String::as_str)
            } else if let Some(schema) = script.settings().schema() {
                Some(schema)
            } else {
                let base = &Self::successful(&layer.outcome)?.base;
                selection
                    .search_path
                    .iter()
                    .map(String::as_str)
                    .find(|name| postgres_schema_exists(base, name))
            };
            layer = self
                .load_extension(
                    &layer,
                    step,
                    &selection.extension_install_owner,
                    schema,
                    &extension_schemas,
                    (args, metadata),
                )
                .await?;
            Self::successful(&layer.outcome)?;
            if step.is_installation()
                && let Some(schema) = schema
            {
                extension_schemas.insert(script.name().to_owned(), schema.to_owned());
            }
        }
        Ok(layer)
    }

    async fn load_extension(
        &self,
        parent: &LoadedLayer,
        step: &ScheduledExtensionScript,
        owner: &str,
        schema: Option<&str>,
        required_schemas: &HashMap<String, String>,
        (args, metadata): (&SqlFunArgs, &SqlFunMetadata),
    ) -> Result<LoadedLayer, SchemaLoadError> {
        let script = step.script();
        let create_installation_schema =
            step.is_installation() && script.settings().schema().is_some();
        let path = ::tokio::fs::canonicalize(script.path())
            .await
            .map_err(|error| SchemaLoadError::source(&error))?;
        if let Some(encoding) = script.settings().encoding() {
            let normalized: String = encoding
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect();
            if !["UTF8", "UNICODE", "SQLASCII"]
                .iter()
                .any(|supported| normalized.eq_ignore_ascii_case(supported))
            {
                return Err(SchemaLoadError::invalid(&format!(
                    "{}: unsupported extension script encoding {encoding}",
                    path.display()
                )));
            }
        }
        let text = ::tokio::fs::read_to_string(&path)
            .await
            .map_err(|error| SchemaLoadError::source(&error))?;
        let (sql, search_path) =
            extension_script::prepare(&text, script.settings(), owner, schema, required_schemas)
                .map_err(|error| {
                    SchemaLoadError::invalid(&format!("{}: {error}", path.display()))
                })?;
        let snapshot = SqlFileSnapshot::from_text(&path, sql);
        let mut hasher = Hasher::new();
        hasher.append_str("extension");
        hasher.append_str(script.name());
        hasher.append_str(&::serde_json::to_string(&schema).expect("schema serialization"));
        hasher.append_str(if create_installation_schema {
            "create-schema"
        } else {
            "existing-schema"
        });
        hasher.append_str(snapshot.content_hash());
        hasher.append_str(
            &::serde_json::to_string(script.settings().requires()).expect("requires serialization"),
        );
        hasher.append_str(
            &::serde_json::to_string(&search_path).expect("string array serialization"),
        );
        let hash = hasher.finish();
        let key = parent.key.layer(&hash, &path)?;
        if let Some(outcome) = self.layers.lookup(&key) {
            return Ok(LoadedLayer {
                key,
                hash: Some(hash),
                outcome,
            });
        }
        let search_path: Vec<_> = search_path
            .iter()
            .map(|name| SchemaName::from(name))
            .collect();
        let extension = script.name().to_owned();
        let requires = script.settings().requires().to_vec();
        let schema = schema.map(str::to_owned);
        let parent = parent.clone();
        let args = args.clone();
        let metadata = metadata.clone();
        let layers = Arc::clone(&self.layers);
        ::tokio::task::spawn_blocking(move || {
            let base = Self::successful(&parent.outcome)?;
            let parsed = PostgresDialect::parse_extension_snapshot(
                &snapshot,
                &base.base,
                &args,
                &metadata,
                &search_path,
                (&extension, schema.as_deref(), &requires),
                create_installation_schema,
            );
            let outcome = Self::outcome(parsed, &path, &base.diagnostics)?;
            let outcome = layers.publish(&key, &outcome);
            Ok(LoadedLayer {
                key,
                hash: Some(hash),
                outcome,
            })
        })
        .await
        .expect("extension loader panicked")
    }

    async fn load_layer(
        &self,
        parent: &LoadedLayer,
        path: &Path,
        expected_hash: Option<&str>,
        args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
        layer: FileLayer<'_>,
    ) -> Result<LoadedLayer, SchemaLoadError> {
        Self::successful(&parent.outcome)?;
        let requested = std::path::absolute(path).map_err(|e| SchemaLoadError::source(&e))?;
        if let Some(hash) = expected_hash {
            let canonical = self
                .known_paths
                .lock()
                .expect("known schema paths")
                .get(&requested)
                .cloned()
                .unwrap_or_else(|| requested.clone());
            let key = parent.key.layer(hash, &canonical)?;
            if let Some(outcome) = self.layers.lookup(&key) {
                return Ok(LoadedLayer {
                    key,
                    hash: Some(hash.to_owned()),
                    outcome,
                });
            }
        }
        let hashes = Arc::clone(&self.hashes);
        let use_path_hash = expected_hash.is_none();
        let path = requested.clone();
        let (path, token, cached) = ::tokio::task::spawn_blocking(move || {
            let path = path
                .canonicalize()
                .map_err(|e| SchemaLoadError::source(&e))?;
            let token = hashes
                .begin(&path)
                .map_err(|e| SchemaLoadError::source(&e))?;
            // On an explicit layer miss the client needs the actual dump hash.
            // Equal file metadata cannot establish that the bytes still match.
            let cached = if use_path_hash {
                hashes.lookup(&path, token)
            } else {
                None
            };
            Ok::<_, SchemaLoadError>((path, token, cached))
        })
        .await
        .expect("file lookup task panicked")?;
        self.known_paths
            .lock()
            .expect("known schema paths")
            .insert(requested, path.clone());
        if let Some(hash) = expected_hash {
            let key = parent.key.layer(hash, &path)?;
            if let Some(outcome) = self.layers.lookup(&key) {
                return Ok(LoadedLayer {
                    key,
                    hash: Some(hash.to_owned()),
                    outcome,
                });
            }
        }
        if let Some(hash) = cached {
            let key = parent.key.layer(&hash, &path)?;
            if let Some(outcome) = self.layers.lookup(&key) {
                return Ok(LoadedLayer {
                    key,
                    hash: Some(hash),
                    outcome,
                });
            }
        }
        let builtin_schema = matches!(layer, FileLayer::Builtin);
        let lint = match layer {
            FileLayer::Project(lint) => lint,
            _ => None,
        };
        let snapshot = ::tokio::task::spawn_blocking(move || {
            SqlFileSnapshot::read(&path).map_err(|e| SchemaLoadError::source(&e))
        })
        .await
        .expect("SQL reader panicked")?;
        let (sender, receiver) = ::tokio::sync::oneshot::channel();
        let observer = lint.as_ref().map(|lint| DumpWarningObserver {
            configuration: lint.configuration.clone(),
            sender,
        });
        let loaded = self
            .resolve_layer(
                parent,
                snapshot,
                token,
                args,
                metadata,
                (builtin_schema, observer),
            )
            .await?;
        if let Some(lint) = lint
            && let Ok(warnings) = receiver.await
        {
            lint.warnings.extend(warnings);
        }
        Ok(loaded)
    }

    async fn resolve_layer(
        &self,
        parent: &LoadedLayer,
        snapshot: SqlFileSnapshot,
        token: ReadToken,
        args: &SqlFunArgs,
        metadata: &SqlFunMetadata,
        (builtin_schema, observer): (bool, Option<DumpWarningObserver>),
    ) -> Result<LoadedLayer, SchemaLoadError> {
        let path = snapshot.path().to_path_buf();
        let hash = snapshot.content_hash();
        let candidate = parent.key.layer(hash, &path)?;
        if let Some(outcome) = self.layers.lookup(&candidate) {
            let _ = self.hashes.populate(&path, token, hash);
            return Ok(LoadedLayer {
                key: candidate,
                hash: Some(hash.to_owned()),
                outcome,
            });
        }
        let pending = LayerLoadKey {
            parent: parent.key.clone(),
            path: path.clone(),
            generation: FileHashCache::generation(token),
            observed_hash: hash.to_owned(),
        };
        let args = args.clone();
        let metadata = metadata.clone();
        let parent = parent.clone();
        let hashes = Arc::clone(&self.hashes);
        let layers = Arc::clone(&self.layers);
        self.inflight
            .load(&pending, move || async move {
                ::tokio::task::spawn_blocking(move || {
                    let base = Self::successful(&parent.outcome)?;
                    let parsed = if let Some(observer) = observer {
                        observer.parse(&snapshot, &base.base, &args, &metadata)
                    } else if builtin_schema {
                        PostgresDialect::parse_builtin_schema_snapshot(
                            &snapshot, &base.base, &args, &metadata,
                        )
                    } else {
                        PostgresDialect::parse_shared_schema_snapshot(
                            &snapshot, &base.base, &args, &metadata, None,
                        )
                    };
                    let outcome = Self::outcome(parsed, &path, &base.diagnostics)?;
                    let actual = snapshot.content_hash().to_owned();
                    let key = parent.key.layer(&actual, &path)?;
                    let outcome = layers.publish(&key, &outcome);
                    // Context publication is valid independently of path invalidation.
                    // Removal after read must not discard the content-addressed result.
                    let _ = hashes.populate(&path, token, &actual);
                    Ok(LoadedLayer {
                        key,
                        hash: Some(actual),
                        outcome,
                    })
                })
                .await
                .expect("schema loader panicked")
            })
            .await
    }
}
