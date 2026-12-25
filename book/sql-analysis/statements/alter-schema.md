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

After a rename, listings of sequences and foreign tables can omit
objects or show their original names. See
[#1796](https://github.com/kazuk/sql-fun/issues/1796).

Dependency checks for routines, operators, operator classes and families,
collations, conversions and text search objects can still use the original
qualified name. See [#1721](https://github.com/kazuk/sql-fun/issues/1721)
and [#1800](https://github.com/kazuk/sql-fun/issues/1800).

After a schema rename, diagnostics for a text search configuration may
show its original name. A cascading drop can target that old name.
See [#1840](https://github.com/kazuk/sql-fun/issues/1840).
