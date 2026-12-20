# pg_lake

## Tested versions

This check used [pg_lake v3.7.5](https://github.com/Snowflake-Labs/pg_lake/tree/v3.7.5),
the PostgreSQL 18.7 builtin catalog and the sql-fun CLI and server from
[617a9b04](https://github.com/kazuk/sql-fun/tree/617a9b04).
The `pg_lake.control` file sets `default_version` to `3.7`. Each dependency
has its own control file and version history.

## Setup

### Stage the extension files

Follow the [installation guide](../installation.md). Start in a scratch
directory and set `sql_fun_home` to the absolute path of a fresh sql-fun
home with the PostgreSQL 18 catalog and bundled extensions, including
`btree_gist`. Use Git to obtain the control files and versioned scripts
from the release tag.

```sh
git clone --depth 1 --branch v3.7.5 https://github.com/Snowflake-Labs/pg_lake.git
extension_dir="$sql_fun_home/postgres/18/extensions"
for e in pg_extension_base pg_map pg_lake_engine pg_lake_iceberg \
         pg_lake_table pg_lake_copy pg_lake
do
  cp "pg_lake/$e/$e.control" "pg_lake/$e/$e"--*.sql "$extension_dir/"
done
```

### Select the extension in a datasource

Save this as `Cargo.toml` in the scratch directory.

```toml
[package]
name = "lake-example"
version = "0.1.0"

[package.metadata.database.lake]
engine = "PostgreSQL"
dialect = "postgres"
version = "18"
connector = "tokio-postgres"
extensions = [{ name = "pg_lake" }]
```

## Initialization and SQL analysis

### Check initialization

Compare the builtin catalog with the same catalog after requesting
`pg_lake`. The loader follows the control files' dependency lists,
starting with the requirements of `pg_lake_table` and `pg_lake_copy`.

```sh
for level in builtin extensions
do
  sql-fun --sql-fun-home "$sql_fun_home" --metadata-file "$PWD/Cargo.toml" \
    --datasource lake analyze --schema-level "$level" 'SELECT 1 AS n'
done
```

The builtin check returned `n` of type `pg_catalog.int4`. **Extension
initialization failed** before the query could be analyzed. The error was
`unexpected input :top-level PostgreSQL statement`. The API returned no
context handle for inspecting pg_lake objects.

### Locate the failure

To repeat the dependency checks, replace `pg_lake` in the datasource
selection with one name at a time and repeat the commands above.

- `pg_lake_iceberg` reproduced the error even with `version = "3.0"`.
  Its [installation script](https://github.com/Snowflake-Labs/pg_lake/blob/v3.7.5/pg_lake_iceberg/pg_lake_iceberg--3.0.sql#L16)
  moves a view to another schema. sql-fun rejects
  [ALTER VIEW … SET SCHEMA](../sql-analysis/statements/alter-view.md)
  ([#544](https://github.com/kazuk/sql-fun/issues/544)).
- `pg_lake_engine` reported missing role `lake_write` in grants. The
  [DO block](../sql-analysis/statements/do.md) that creates it has no
  effect on the offline catalog. The update from 3.0 to 3.1 also failed
  to resolve `map_type.create('TEXT','TEXT')`
  ([#1744](https://github.com/kazuk/sql-fun/issues/1744)).
- `pg_extension_base`, `pg_map` and `btree_gist` each passed the
  initialization check in isolation.

### Check a dependency function

With only `pg_map` selected, analyze each statement separately at the
extensions level.

```sql
SELECT map_type.create('TEXT', 'TEXT');
SELECT map_type.create('TEXT'::regtype, 'TEXT'::regtype);
SELECT map_type.create(true, false);
```

The first and third calls reported `function_overload_resolution_failed`.
The second returned `pg_catalog.regtype`. The explicit casts show that
sql-fun can resolve the declared function in isolation.

## Limitations and validation evidence

Initialization blocked analysis of the [upstream examples](https://github.com/Snowflake-Labs/pg_lake/tree/v3.7.5#readme).
Support remains unverified for foreign tables with file-derived or explicit
columns, Iceberg table creation and inserts, joins with ordinary tables,
map types created by the extension and calls to `lake.version()`.
See [the validation record](https://github.com/kazuk/sql-fun/issues/1736)
for the checks and diagnostics.
