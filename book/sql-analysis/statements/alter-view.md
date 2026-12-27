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

PostgreSQL ordinary and materialized views support renaming the relation,
renaming an output column and moving the relation to another schema. Use the
new names in subsequent statements. For example, given a table
`public.items(id integer)` and an existing schema `reports`:

```sql
CREATE VIEW public.item_ids AS SELECT id FROM public.items;
ALTER VIEW public.item_ids ALTER COLUMN id SET DEFAULT 4;
ALTER VIEW public.item_ids RENAME COLUMN id TO item_id;
ALTER VIEW public.item_ids RENAME TO identifiers;
ALTER VIEW public.identifiers SET SCHEMA reports;
SELECT item_id FROM reports.identifiers;
```

The default follows the output column. The underlying table column keeps its
name. A sequence owned by that output column moves with the view and is
removed when the view is dropped. PostgreSQL also accepts the `ALTER TABLE`
spelling for these changes.

For ordinary views, `SET` and `RESET` update view options. For example:

```sql
ALTER VIEW reports.identifiers SET (security_invoker = true, check_option = local);
ALTER VIEW reports.identifiers RESET (security_invoker);
```

Analysis retains the security and check options. It does not evaluate
permissions or execute row checks. Trigger and rule activation commands
are rejected under `ALTER VIEW`. These operations do not add SQLite support.

### Materialized view settings

Use `ALTER MATERIALIZED VIEW` for column statistics, attribute options,
storage, compression, clustering, access method, tablespace and storage
parameters. Analysis records declarations without moving physical data or
testing storage compatibility. `DEPENDS ON EXTENSION` registers automatic
removal with the extension. `NO DEPENDS ON EXTENSION` removes that dependency.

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

### Moving all materialized views in a tablespace

`ALTER MATERIALIZED VIEW ALL IN TABLESPACE` selects materialized views by
their current tablespace and optional `OWNED BY` filter. A previous move
changes the set selected by the next statement. Both source and destination
must exist in the catalog. When an `OWNED BY` filter cannot be evaluated
for a member, analysis reports a diagnostic and leaves the statement unapplied.
See [tablespace placement](tablespaces.md#placement) for omitted clauses.
`NOWAIT` does not acquire locks during offline analysis.
