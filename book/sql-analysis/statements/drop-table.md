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
keys on surviving tables, and defaults on surviving tables that reference a
removed owned sequence. It can also remove a column on a surviving table
that uses the dropped table's row or array type, along with that column's
supported dependents, such as views that reference the removed column. The
surviving table keeps its other columns in order, and its row type reflects
the remaining columns. A failed multi-table drop leaves all targets and
dependents in place.

When a table's row or array type is used by a standalone composite type,
CASCADE removes the affected attributes and keeps the composite and its array
type. Views that use removed attributes are removed as well. CASCADE also
removes dependent routine overloads, operators, and operator classes. Other
overloads with the same name remain callable.

Views with bound references to removed owned sequences remain subject to
CASCADE after a [sequence rename](sequences.md#rename-sequences).

When CASCADE requires a removal that analysis does not support, it reports
`drop_table_unsupported_cascade` and leaves the catalog unchanged. This includes
[unsupported view dependencies such as surviving view defaults][views].

Outside an extension's script, an owned sequence belonging to that extension
blocks RESTRICT. CASCADE removes the extension and its members when schema
analysis can apply every required removal. It also drops dependent columns that
use extension-member types while preserving their tables.

Extension members such as operator families and schemas cannot yet be removed
by schema analysis. For example, if an owned sequence belongs to hstore, its
operator families cause CASCADE to report `drop_table_unsupported_cascade`
and leave the table and extension in place ([#1528][extension-member-removal]).

## SQLite and Turso

Schema analysis records DROP TABLE as metadata. The table and its name remain
visible. An absent target produces a diagnostic even with IF EXISTS.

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

[views]: https://github.com/kazuk/sql-fun/issues/1197
[extension-member-removal]: https://github.com/kazuk/sql-fun/issues/1528
