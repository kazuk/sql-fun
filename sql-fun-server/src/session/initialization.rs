use crate::{
    Api, InitializedSchema, SchemaLoadError, SchemaSelection, schema_cache::ProjectDumpLints,
};
use std::path::PathBuf;

use ::sql_fun_core::SqlFunArgs;
use ::sql_fun_server_api::{SqlFunServerApiError, payloads::InitializeSchemaArgs};

/// Validated schema selection using configuration restored by core.
pub(super) struct Initialization {
    home: PathBuf,
    selection: SchemaSelection,
    rewrite_options: ::sql_fun_core::RewriteOptions,
    lint_configuration: ::sql_fun_core::LintConfigurations,
    lint_path: Option<PathBuf>,
}

impl Initialization {
    pub(super) fn from_request(
        request: &InitializeSchemaArgs,
    ) -> Result<Self, SqlFunServerApiError> {
        Self::resolve(request).map_err(SqlFunServerApiError::new_schema_context_initialize_failed)
    }

    fn resolve(request: &InitializeSchemaArgs) -> Result<Self, SchemaLoadError> {
        if request.datasource().is_empty() {
            return Err(SchemaLoadError::source(&"explicit datasource is required"));
        }
        let args = SqlFunArgs::from_environments(request.environments())
            .map_err(|error| SchemaLoadError::source(&error))?;
        let metadata = args
            .selected_metadata(request.datasource())
            .map_err(|error| SchemaLoadError::source(&error))?;
        let home = args
            .sql_fun_home()
            .map_err(|error| SchemaLoadError::source(&error))?;
        let level = request.level();
        let files = if level.includes_extensions() {
            let directory = args
                .postgres_extensions_dir(&metadata)
                .map_err(|error| SchemaLoadError::source(&error))?;
            args.postgres_extensions(&metadata)
                .scheduled_scripts(&directory)
                .map_err(|error| SchemaLoadError::source(&error))?
        } else {
            Vec::new()
        };
        let mut selection = SchemaSelection::for_level(
            request.datasource(),
            &args,
            &metadata,
            &[],
            request.schema_dump().as_deref(),
            request.expected_hash().as_deref(),
            level,
        )?;
        selection.set_extension_scripts(files);
        let (lint_configuration, lint_path) = if level.includes_project() {
            (
                metadata
                    .load_lint_configuration()
                    .map_err(|error| SchemaLoadError::source(&error))?,
                metadata
                    .lint_configuration()
                    .map(std::path::Path::to_path_buf),
            )
        } else {
            (::sql_fun_core::LintConfigurations::default(), None)
        };
        Ok(Self {
            home,
            selection,
            rewrite_options: *metadata.rewrite_options(),
            lint_configuration,
            lint_path,
        })
    }

    pub(super) const fn rewrite_options(&self) -> &::sql_fun_core::RewriteOptions {
        &self.rewrite_options
    }

    pub(super) const fn lint_configuration(&self) -> &::sql_fun_core::LintConfigurations {
        &self.lint_configuration
    }

    pub(super) fn lint_path(&self) -> Option<&std::path::Path> {
        self.lint_path.as_deref()
    }

    #[cfg(test)]
    pub(super) async fn initialize(
        &self,
        api: &Api,
    ) -> Result<InitializedSchema, SqlFunServerApiError> {
        self.initialize_with_warnings(api, &mut Vec::new()).await
    }

    pub(super) async fn initialize_with_warnings(
        &self,
        api: &Api,
        warnings: &mut Vec<::sql_fun_server_api::payloads::AnalysisProbrem>,
    ) -> Result<InitializedSchema, SqlFunServerApiError> {
        let lint = ProjectDumpLints::new(&self.lint_configuration, warnings);
        let service = api
            .schema_cache_service(&self.home)
            .map_err(SqlFunServerApiError::new_schema_context_initialize_failed)?;
        service
            .initialize_with_lints(&self.selection, Some(lint))
            .await
            .map_err(SqlFunServerApiError::new_schema_context_initialize_failed)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        Api, schema_cache::SchemaProject, session::initialization::Initialization,
        test_helpers::extension_initialization_request,
    };
    use ::sql_fun_sqlast::names::{FullName, TableName};

    // Timed-out tests removed in 6c638d590e2fae208fb2c78c85156ed7cf2dd073.
    #[tokio::test]
    async fn extension_initialization_interleaves_updates_and_prerequisites() {
        let project = SchemaProject::new();
        let request = extension_initialization_request(
            &project,
            "a",
            &[
                ("a.control", "default_version = 3\nschema = 'A Schema'"),
                ("a--1.sql", "CREATE TABLE installed (id int4 PRIMARY KEY);"),
                ("a--2.control", "requires = 'b'"),
                (
                    "a--1--2.sql",
                    "ALTER TABLE @extschema:b@.dependent RENAME TO updated;",
                ),
                (
                    "a--2--3.sql",
                    "ALTER TABLE @extschema@.installed RENAME TO finished;",
                ),
                (
                    "b.control",
                    "default_version = 1\nschema = 'B Schema'\nrequires = 'a'",
                ),
                (
                    "b--1.sql",
                    "CREATE TABLE dependent (id int4 REFERENCES @extschema:a@.installed (id));",
                ),
            ],
        );
        let api = Api {
            schema_cache: std::sync::OnceLock::new(),
        };
        let initialized = Initialization::from_request(&request)
            .unwrap()
            .initialize(&api)
            .await
            .unwrap();

        assert!(
            initialized
                .analysis()
                .diagnostics()
                .iter()
                .all(|layer| layer.problems().is_empty()),
            "extension scripts should analyze without diagnostics"
        );
        let base = initialized.base_context();
        for (schema, name) in [("A Schema", "finished"), ("B Schema", "updated")] {
            let table = TableName::from(FullName::with_schema(schema, name));
            assert!(
                base.catalog().get_table(&table).is_some(),
                "{schema}.{name}"
            );
        }
    }

    #[tokio::test]
    async fn earthdistance_uses_implicit_cubes_installation_schema() {
        let project = SchemaProject::new();
        let request = extension_initialization_request(
            &project,
            "earthdistance",
            &[
                (
                    "cube.control",
                    "default_version = 1\nschema = 'Cube Schema'",
                ),
                (
                    "cube--1.sql",
                    "CREATE TABLE cube_definition (id int4 PRIMARY KEY);",
                ),
                (
                    "earthdistance.control",
                    "default_version = 1\nrequires = 'cube'",
                ),
                (
                    "earthdistance--1.sql",
                    "CREATE TABLE earth_definition (id int4 REFERENCES @extschema:cube@.cube_definition (id));",
                ),
            ],
        );
        let api = Api {
            schema_cache: std::sync::OnceLock::new(),
        };
        let initialized = Initialization::from_request(&request)
            .unwrap()
            .initialize(&api)
            .await
            .unwrap();

        assert!(
            initialized
                .analysis()
                .diagnostics()
                .iter()
                .all(|layer| layer.problems().is_empty()),
            "extension scripts should analyze without diagnostics"
        );
        let base = initialized.base_context();
        for (schema, name) in [
            ("Cube Schema", "cube_definition"),
            ("public", "earth_definition"),
        ] {
            let table = TableName::from(FullName::with_schema(schema, name));
            assert!(
                base.catalog().get_table(&table).is_some(),
                "{schema}.{name}"
            );
        }
    }
}
