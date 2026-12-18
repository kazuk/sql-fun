# ALTER INDEX

## Overview

Schema analysis supports `ALTER INDEX [IF EXISTS] name SET (...)` and `RESET
(...)` for built-in B-tree storage parameters: `fillfactor`,
`deduplicate_items`, and `vacuum_cleanup_index_scale_factor`. Settings supplied
by `CREATE INDEX ... WITH (...)` are retained for subsequent alterations.
`RESET` removes explicit overrides, including a successful no-op for an unknown
parameter name, following PostgreSQL behavior.

`ALTER INDEX [IF EXISTS] name ALTER [COLUMN] n SET STATISTICS value` supports
expression key columns, addressed by their one-based position in the index.
Ordinary key columns and included columns cannot receive index statistics. Use
`-1` to reset to the database's statistics default; values above 10000 are
lowered to 10000 with a warning. The analyzer does not choose the database's
configured default value.

Storage and statistics alterations resolve the target against the schema search
path and update the index used by subsequent schema statements. A rejected
statement leaves the catalog unchanged. For these operations, `IF EXISTS`
skips an absent target and reports a target of another relation kind.

## Rename

`ALTER INDEX [IF EXISTS] name RENAME TO new_name` resolves the target through
the schema search path unless the name is schema-qualified. The index keeps
its schema and table. Subsequent statements see the new name. A destination
already used by a relation in that schema, including the index's current
name, causes an error. `IF EXISTS` skips an absent target.

When the index backs a named primary key or unique constraint, the owning
constraint takes the new name as well. A constraint with that name on the
owning table also causes an error. Foreign keys and a table's selected
`REPLICA IDENTITY` index remain associated with the renamed index. Rejected
renames leave the catalog unchanged.

When the name resolves to a table or sequence, PostgreSQL renames that
object. sql-fun reports [index_rename_kind_mismatch](../../diagnostics/index_rename_kind_mismatch.md)
and applies the same checks and catalog changes as a table or sequence rename.
For example, after `ALTER INDEX items RENAME TO products` on a table named
`items`, subsequent statements see the table as `products`. Use `ALTER TABLE`
or `ALTER SEQUENCE` to make the intended kind explicit.

PostgreSQL also permits this syntax for views, materialized views and foreign
tables. Analysis currently stops at these unimplemented renames. [Issue #1387](https://github.com/kazuk/sql-fun/issues/1387)
tracks the remaining cases. PostgreSQL rejects standalone composite types.

Other access-method storage parameters, `SET TABLESPACE`, extension
dependencies, `ALL IN TABLESPACE`, and `ATTACH PARTITION` remain unimplemented.

## Dialect and engine-specific behavior

This page describes PostgreSQL schema analysis. SQLite CREATE/ALTER INDEX
semantic application is not established by recognizing an index statement. See
[CREATE INDEX](create-index.md) for retained creation metadata.

## Diagnostics

- [index_invalid_alteration](../../diagnostics/index_invalid_alteration.md)
  reports a missing target without `IF EXISTS`, an invalid target kind for a
  checked operation, or an invalid storage or statistics setting.
- [conflicting_creation](../../diagnostics/conflicting_creation.md) reports a
  rename destination already used by a relation or an owning-table constraint.
- [index_statistics_clamped](../../diagnostics/index_statistics_clamped.md): a
  statistics target above 10000 is reduced with a warning.
