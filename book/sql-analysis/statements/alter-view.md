# ALTER VIEW

## Overview

PostgreSQL view column defaults can be set or removed for subsequent write
analysis:

```sql
ALTER VIEW public.item_names ALTER COLUMN label SET DEFAULT 'unnamed';
ALTER VIEW public.item_names ALTER COLUMN label DROP DEFAULT;
```

The target must be an ordinary view and the default column must exist. Changes
are validated before the view is updated; an invalid column leaves the view
unchanged. Effective view defaults override underlying defaults for the writable
columns described at [CREATE VIEW](create-view.md#writable-views). Defaults are
analyzed expressions, not executed values. Ownership changes use [ALTER … OWNER
TO](alter-owner.md).

A default referencing a named type can block removal of that type with
`DROP TYPE ... RESTRICT`. With `CASCADE`, schema analysis removes the
affected column default. The view and its other defaults remain available.

## Dialect and engine-specific behavior

This describes implemented PostgreSQL view-default behavior. Enable/disable
trigger or rule ALTER VIEW operations are rejected by the view alteration path;
broader ALTER VIEW operations remain incomplete. Do not infer support for SQLite
ALTER VIEW or arbitrary PostgreSQL view alterations from CREATE VIEW support.

PostgreSQL `ALTER VIEW … SET SCHEMA` and `ALTER VIEW … RENAME COLUMN` can fail during schema context
initialization with an unexpected top-level PostgreSQL statement error.
`ALTER VIEW … RENAME TO` does not update the analyzed catalog.
SET/RESET view options also lack semantic application. These limitations are
tracked in
[#544](https://github.com/kazuk/sql-fun/issues/544).

## Diagnostics

- [view_not_found](../../diagnostics/view_not_found.md): the requested view is
  absent on an applicable lookup path.
- [view_unknown_default_column](../../diagnostics/view_unknown_default_column.md):
  SET/DROP DEFAULT refers to a missing view output column.
- [view_invalid_alter](../../diagnostics/view_invalid_alter.md): a checked view
  alteration such as enabling/disabling a trigger or rule is invalid.

Default expressions can emit the shared expression diagnostics.

### PostgreSQL materialized view replica identity

Both `ALTER MATERIALIZED VIEW` and `ALTER TABLE` can set replica identity on a
PostgreSQL materialized view. New materialized views start in `DEFAULT` mode.
Analysis records `DEFAULT`, `FULL`, and `NOTHING` as schema metadata. Repeated
actions in one statement apply in order. `IF EXISTS` skips missing targets and
still reports incompatible relation kinds.

```sql
ALTER MATERIALIZED VIEW public.item_summary REPLICA IDENTITY FULL;
```

`USING INDEX` looks up the name in the materialized view's schema. A missing
or ineligible index reports
[replica_identity_invalid](../../diagnostics/replica_identity_invalid.md).
An otherwise eligible unique index is rejected when its key columns lack
physical NOT NULL constraints. Query results inferred to be non-null and
projections of NOT NULL table columns or domains do not supply those constraints
on a materialized view. Rejected actions leave the configured mode unchanged.

Combining replica identity with other ALTER operation families remains
unsupported ([#1382](https://github.com/kazuk/sql-fun/issues/1382)).
