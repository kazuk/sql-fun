# drop_view_wrong_kind

## Code and severity

Code: `drop_view_wrong_kind`. Severity: Error.

## When it is reported

A PostgreSQL `DROP VIEW` or `DROP MATERIALIZED VIEW` resolves a requested
name to a relation of a different kind. For example, `DROP MATERIALIZED VIEW`
rejects a name that resolves to an ordinary view even with `IF EXISTS`.
SQLite reports the same diagnostic when the visible relation is a table,
including with `IF EXISTS`.

## What analysis knows and does not know

The diagnostic names the visible relation and its kind. The drop leaves
all targets available.

## How to address it

Check the relation name and its schema. Use the drop statement for the
resolved relation kind if that is the relation you intend to remove.

## Example

```sql
CREATE TABLE public.items (id integer);
DROP VIEW IF EXISTS public.items;
```

## Related diagnostics

See [PostgreSQL view removal](../sql-analysis/statements.md#postgresql-view-removal)
and [SQLite and Turso view removal](../sql-analysis/statements.md#sqlite-and-turso-view-removal).
