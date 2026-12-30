# DROP TABLE

## PostgreSQL

Schema analysis removes successfully dropped tables, their columns, and their
generated row and array types from the catalog used by subsequent statements.
A later CREATE can reuse the table name.

```sql
DROP TABLE IF EXISTS public.items;
```

IF EXISTS skips absent tables. An explicit RESTRICT, or omission of CASCADE,
allows the removal of table-owned objects such as indexes and owned sequences.
An external dependency blocks the drop. Foreign keys between tables in the same
drop list do not block it.

CASCADE also removes supported dependents, including dependent views, foreign
keys on surviving tables, and defaults on surviving tables or views that
reference a removed owned sequence. Ordinary and materialized views with a
bound query reference to a removed owned sequence are also removed. CASCADE
can also remove a column on a surviving table that uses the dropped table's
row or array type, along with that column's supported dependents. The surviving
table keeps its other columns in order, and its row type reflects the remaining
columns. A failed multi-table drop leaves all targets and dependents in place.

When a table's row or array type is used by a standalone composite type,
CASCADE removes the affected attributes and keeps the composite and its array
type. CASCADE also removes dependent routine overloads, operators, and
operator classes. Other overloads with the same name remain callable.

A view or ordinary rule can depend on a table through a relation or column
reference. `RESTRICT` blocks removal when such a dependent would survive, and
`CASCADE` removes it.

When CASCADE requires a removal that analysis does not support, it reports
`drop_table_unsupported_cascade` and leaves the catalog unchanged.

Outside an extension's script, an owned sequence belonging to that extension
blocks RESTRICT. CASCADE removes the extension and follows registered
dependencies for its members, including tables, sequences, views, materialized
views, types, domains, routines, operators, operator classes, operator families
casts and [encoding conversions](create-conversion.md). It drops dependent
columns that use extension-member types while preserving their tables.

## SQLite and Turso

After a successful DROP TABLE, later statements can no longer resolve the
table, even when an earlier schema file defined it. CREATE TABLE can reuse
the name. IF EXISTS skips a missing table without a diagnostic. SQLite also
removes triggers owned by the dropped table.

## Diagnostics

- [table_not_found](../../diagnostics/table_not_found.md) reports an absent
  required target.
- [drop_table_wrong_kind](../../diagnostics/drop_table_wrong_kind.md)
  reports a visible relation of a different kind.
- [drop_table_cross_database](../../diagnostics/drop_table_cross_database.md)
  reports a target in another database.
- [drop_table_extension_member](../../diagnostics/drop_table_extension_member.md)
  reports a table required by an extension.
- [drop_table_dependency](../../diagnostics/drop_table_dependency.md)
  reports an external dependent under RESTRICT.
- [drop_table_unsupported_cascade](../../diagnostics/drop_table_unsupported_cascade.md)
  reports a required catalog removal that
  analysis cannot apply.
