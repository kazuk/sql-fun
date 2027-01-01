# Configure a non-bundled PostgreSQL extension

You can supply PostgreSQL extension files for offline SQL analysis without
installing the extension on a running server. Check the examples for tested
versions, setup commands and known limitations.

- [pgvector](pgvector.md) shows how to check the result type of a distance expression.
- [pg_lake](pg_lake.md) covers an extension with several dependencies.
- [Citus](citus.md) covers separate checks for Citus and Citus Columnar.

## Stage the extension files

Follow the [installation guide](../installation.md) to install the CLI,
server and builtin catalog for your PostgreSQL major version. Use a clean
catalog to avoid conflicts with objects already present in an extracted catalog.

Choose an extension release compatible with that major version. Copy its
control file, versioned installation script and required update scripts into
`<sql-fun-home>/postgres/<major>/extensions/`. Include the files for dependencies
listed in `requires` and their dependencies. If you select another directory
with [`--postgres-extensions-dir` or `SQL_FUN_EXTENSIONS_DIR`](../cli/index.md),
keep the required files together there.

## Select and check the extension

In the datasource's Cargo metadata, set `extensions` to a list of entries
such as `{ name = "vector" }`. Use the name from the control filename
without `.control`. To request a particular SQL version, add `version` to
the entry. Otherwise sql-fun uses the control file's `default_version`,
which can differ from the release number.

A schema named by the control file is created in the analysis catalog if
needed at installation. Otherwise installation uses the first existing
schema in the datasource search path. An update starts in the registered
installation schema.

Run [`analyze --schema-level extensions`](../cli/analyze.md#schema-loading)
with that datasource. Start with `SELECT 1` to check initialization, then
check the inferred result types and diagnostics for queries that use the
extension. See [CREATE EXTENSION](../sql-analysis/statements/create-extension.md)
for the limits of offline analysis.
