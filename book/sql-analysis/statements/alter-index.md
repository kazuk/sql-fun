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

When an index backs a named primary key, unique constraint or exclusion
constraint, both names change together. A constraint with that name on the
owning table also causes an error. Foreign keys and a table's selected
`REPLICA IDENTITY` index remain associated with the renamed index. Rejected
renames leave the catalog unchanged.

PostgreSQL also accepts a table, sequence, view, materialized view or foreign
table as the target of `ALTER INDEX ... RENAME TO`. sql-fun reports
[index_rename_kind_mismatch](../../diagnostics/index_rename_kind_mismatch.md)
and applies the rename rules for the resolved object. PostgreSQL rejects
standalone composite types.

For example, after `ALTER INDEX items RENAME TO products` on a view named
`items`, subsequent statements see the view as `products`. Use
`ALTER VIEW items RENAME TO products` to make the intended kind explicit.

For a non-B-tree index, `SET (...)` or `RESET (...)` stops schema analysis
with a panic. Support is tracked in [#658](https://github.com/kazuk/sql-fun/issues/658).

## Tablespace

`ALTER INDEX [IF EXISTS] name SET TABLESPACE destination` updates the index's
placement in the analysis catalog. The destination must exist. A missing index
is skipped with `IF EXISTS`. Later statements see the updated placement.

`ALTER INDEX ALL IN TABLESPACE source [OWNED BY role, ...] SET TABLESPACE
destination [NOWAIT]` moves matching indexes in the catalog. Both tablespaces
must exist, and neither may be `pg_global`. Temporary and system indexes are
excluded. The owner filter uses the owning table or materialized view; if an
owner cannot be determined, analysis reports a diagnostic and applies no move.
Offline analysis does not acquire locks for `NOWAIT`, check live database
permissions, or move physical files.

## Extension dependencies

`ALTER INDEX name DEPENDS ON EXTENSION extension_name` records an automatic
dependency on an installed extension. `NO DEPENDS ON EXTENSION` removes it.
Both names must resolve, and repeating either operation succeeds. An ordinary
index can still be dropped independently. Later index changes preserve the
dependency.

Dropping the extension also removes an ordinary dependent index, even with
`RESTRICT`. When the index backs a constraint that would otherwise remain,
`RESTRICT` rejects the extension drop; `CASCADE` removes the constraint and
its index. An attached partition
index cannot be removed independently of both its parent index and its owning
partition table. See [DROP EXTENSION](drop-extension.md).

`ATTACH PARTITION` remains unimplemented ([#660](https://github.com/kazuk/sql-fun/issues/660)).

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
