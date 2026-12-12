# DROP EXTENSION

## PostgreSQL

Schema analysis removes a dropped extension from the catalog used by subsequent
statements. A later CREATE EXTENSION can reuse its name. Extension names are
database-wide, and the statement can list multiple names.

```sql
DROP EXTENSION IF EXISTS earthdistance, cube RESTRICT;
```

IF EXISTS skips absent extensions. An absent target without IF EXISTS prevents
the whole statement from taking effect. Repeating an extension name removes
that extension once.

RESTRICT is the default. It removes supported extension members and objects
owned by them. It rejects a drop when an external object requires one of the
objects being dropped. A dependency between extensions listed together does
not block the statement.

CASCADE also removes supported external dependents, including other extensions
that require a dropped extension. It can remove a column that uses a dropped
extension type while preserving the table and its remaining columns. When
analysis detects a required removal it cannot apply, it rejects the whole
statement.

### Catalog coverage

Schema analysis applies the removal of members such as sequences, tables,
views, types, routines, casts, operators and operator classes. Members whose
removals are still unimplemented can remain visible. For example, hstore's
operator families remain in the analysis catalog after the drop
([#1528][operator-families]), as can schemas created by extension scripts
([#1539][schemas]). A drop that would need to remove a dependent default on a
surviving view can be rejected ([#1197][views]).

### Diagnostics

- [extension_not_found](../../diagnostics/extension_not_found.md) reports an absent required target.
- [drop_extension_dependency](../../diagnostics/drop_extension_dependency.md) reports a dependency that blocks the drop.
- [drop_extension_unsupported_removal](../../diagnostics/drop_extension_unsupported_removal.md) reports a required catalog removal
  that analysis cannot apply.

[operator-families]: https://github.com/kazuk/sql-fun/issues/1528
[schemas]: https://github.com/kazuk/sql-fun/issues/1539
[views]: https://github.com/kazuk/sql-fun/issues/1197
