# Citus

## Tested versions

This check used [Citus v14.0.0](https://github.com/citusdata/citus/releases/tag/v14.0.0),
the PostgreSQL 18.7 builtin catalog and the sql-fun CLI and server from
[57cf03c3](https://github.com/kazuk/sql-fun/tree/57cf03c3).
The Debian package supplies two extensions, `citus` and `citus_columnar`.
Each control file selects SQL version `14.0-1` and schema `pg_catalog`.
Neither lists a required extension.

## Setup

Follow the [installation guide](../installation.md) and use a fresh
sql-fun home with the PostgreSQL 18 catalog. In a scratch directory,
use `curl` and `dpkg-deb` to extract the package without installing it.

```sh
base=https://repos.citusdata.com/community/debian/pool/bookworm/main/p/citus
curl -fsSL "$base/postgresql-18-citus-14.0_14.0.0.citus-1_amd64.deb" -o c.deb
dpkg-deb -x c.deb pkg
extension_dir="$PWD/pkg/usr/share/postgresql/18/extension"
```

Save this as `Cargo.toml` in the scratch directory.

```toml
[package]
name = "citus-example"
version = "0.1.0"

[package.metadata.database.example]
engine = "PostgreSQL"
dialect = "postgres"
version = "18"
connector = "tokio-postgres"
extensions = [{ name = "citus" }]
```

## Initialization and SQL analysis

With `SQL_FUN_HOME` set to the absolute path of your sql-fun home,
compare the builtin catalog with the requested extension layer.

```sh
for level in builtin extensions
do
  sql-fun --postgres-extensions-dir "$extension_dir" \
    --metadata-file "$PWD/Cargo.toml" \
    --datasource example analyze --schema-level "$level" 'SELECT 1 AS n'
done
```

The builtin check returned `n` of type `pg_catalog.int4`. **Initialization
failed** before sql-fun could analyze the query at the extensions level.
To check Columnar separately, change the extension name to
`citus_columnar` and repeat both commands.

- Citus reported `unexpected input :top-level PostgreSQL statement`.
  Line 39 of `citus--8.0-1.sql` uses
  [ALTER TABLE … SET SCHEMA](../sql-analysis/statements/alter-table.md)
  to move `citus.pg_dist_partition` into `pg_catalog`
  ([#1747](https://github.com/kazuk/sql-fun/issues/1747)). Current versions
  analyze the move and resolve the table in the next index declaration.
  In earlier isolated checks,
  the script through line 1576 produced semantic errors. Adding the
  [function rename](../sql-analysis/statements/create-function.md#alter-function)
  on lines 1577–1578 stopped SQL conversion
  ([#1799](https://github.com/kazuk/sql-fun/issues/1799)). Current versions
  support this rename. Full package compatibility remains unverified.
- Columnar reported `unexpected input :VariableSetStmt.args len!=1`.
  Line 116 of `citus_columnar--11.1-1.sql` uses
  [RESET search_path](../sql-analysis/statements/set.md)
  ([#1748](https://github.com/kazuk/sql-fun/issues/1748)). Current versions
  analyze this reset and the [schema rename](../sql-analysis/statements/alter-schema.md)
  on line 256.

To reproduce each failure at the installation version, add
`version = "8.0-1"` for `citus` or `version = "11.1-1"` for
`citus_columnar` alongside `name` in the extension entry.

## Limitations and validation evidence

Neither extension provided a context for object inspection. The
[Citus examples](https://docs.citusdata.com/) remain unverified, including
table creation, inserts, joins and calls to `create_distributed_table`
and `create_reference_table`. Routine resolution, changes to table metadata
and restrictions on distributed tables are separate questions. The
Columnar check could not establish whether `USING columnar` resolves.

See the [validation record][record]
for the isolated checks and diagnostics.

[record]: https://github.com/kazuk/sql-fun/issues/1738#issuecomment-7884047182
