# collation_drop_blocked

## Code and severity

Code: `collation_drop_blocked`. Severity: Error.

## When it is reported

A PostgreSQL DROP COLLATION targets a protected collation or a recorded
dependency prevents removal.

## What analysis knows and does not know

The entire drop is rejected. Even CASCADE cannot directly remove a
system-required collation or an extension member.

## How to address it

Inspect the dependency before using [DROP COLLATION](../sql-analysis/statements/collation.md#drop-collation).
Detach extension members first. In this example, CASCADE would remove the
label column.

## Example

```sql
CREATE COLLATION public.example FROM "C";
CREATE TABLE public.items (id integer, label text COLLATE public.example);
DROP COLLATION public.example RESTRICT;
```

## Related diagnostics

[collation_not_found](collation_not_found.md) reports a missing definition.
