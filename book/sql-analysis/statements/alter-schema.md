# ALTER SCHEMA

## PostgreSQL

After `ALTER SCHEMA ... RENAME TO`, use the new schema name to refer to
existing tables and views in later statements.

```sql
CREATE SCHEMA columnar;
CREATE TABLE columnar.items (id integer);
ALTER SCHEMA columnar RENAME TO columnar_internal;
SELECT id FROM columnar_internal.items;
```

Creating another schema named `columnar` starts an empty schema.
The table remains in `columnar_internal`.

## Diagnostics

If the original schema is missing, analysis reports
[ownership_target_not_found](../../diagnostics/ownership_target_not_found.md).
If the new name is already in use, analysis reports
[conflicting_creation](../../diagnostics/conflicting_creation.md).
In either case, the catalog stays unchanged.

## Limitations

After a rename, listings of sequences, foreign tables and indexes can omit
objects or show their original names. See
[#1796](https://github.com/kazuk/sql-fun/issues/1796).
