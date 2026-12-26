# Citus

## Tested versions

This check used [Citus v14.0.0](https://github.com/citusdata/citus/releases/tag/v14.0.0),
the PostgreSQL 18 builtin catalog and sql-fun
[7f5790ac8](https://github.com/kazuk/sql-fun/tree/7f5790ac8).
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

The builtin check returns `n` of type `pg_catalog.int4`. Both extensions fail
during initialization, before sql-fun can analyze the query. To check Columnar,
change the extension name to `citus_columnar` and repeat both commands.

### Citus

With the default version `14.0-1`, sql-fun reports
`unexpected input :top-level PostgreSQL statement`. The first statement
that stops conversion is line 9 of `citus--8.3-1--9.0-1.sql`
([#1937](https://github.com/kazuk/sql-fun/issues/1937)).

```sql
ALTER FUNCTION citus.find_groupid_for_node SET SCHEMA citus_internal;
```

To see the earlier errors, set the following value in the datasource.

```toml
extensions = [{ name = "citus", version = "8.0-1" }]
```

In `citus--8.0-1.sql`, the view on line 958 and the
`CHECK` constraint on line 1136 both compare `noderole = 'primary'`.
sql-fun treats the literal as `pg_catalog.text` and cannot resolve equality
with `pg_catalog.noderole`. Each comparison reports
`binary_operator_overload_resolution_failed` and `undefined_operator`
([#1935](https://github.com/kazuk/sql-fun/issues/1935)).

### Citus Columnar

In `citus_columnar--11.1-1.sql`, line 146 reports
`invalid_privilege_declaration` because `REVOKE SELECT ON columnar.chunk FROM PUBLIC`
cannot find the table. The views on lines 341, 350, 357 and 367 cannot find
`options`, `stripe`, `chunk_group` and `chunk` in `columnar_internal`.
They report `relation_not_found` and `column_not_found_in_source`
([#1936](https://github.com/kazuk/sql-fun/issues/1936)).

## Unverified behavior

The Citus upgrade statements after the conversion failure remain unchecked.
Neither extension initialized, so object inspection, `USING columnar` and the
[Citus examples](https://docs.citusdata.com/) remain unverified. These include
table creation, inserts, joins and the effects of `create_distributed_table`
and `create_reference_table` on table metadata and query restrictions.
