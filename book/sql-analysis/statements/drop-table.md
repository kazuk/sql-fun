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
removed owned sequence. A failed multi-table drop leaves all targets and
dependents in place.
If analysis loses the link between a view and a renamed owned sequence, the
view can survive the cascade. See the
[sequence rename limitation](sequences.md#rename-sequences) ([#1504][sequence-id]).

When CASCADE requires a removal that analysis does not support, it reports
`drop_table_unsupported_cascade` and leaves the catalog unchanged. This includes
[columns on surviving tables that use a removed row or array type][columns],
[other unsupported consumers of generated types][types], and
[unsupported view dependencies such as surviving view defaults][views].

An owned sequence that belongs to an extension blocks RESTRICT outside that
extension's script. CASCADE would remove the extension, which schema analysis
reports as unsupported ([#1510][extension-sequence]).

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

[columns]: https://github.com/kazuk/sql-fun/issues/1505
[types]: https://github.com/kazuk/sql-fun/issues/1506
[views]: https://github.com/kazuk/sql-fun/issues/1197
[sequence-id]: https://github.com/kazuk/sql-fun/issues/1504
[extension-sequence]: https://github.com/kazuk/sql-fun/issues/1510
