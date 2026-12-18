# `alter_column_identity_default`

## What causes it

SET DEFAULT and DROP DEFAULT cannot change an identity column.

## How to address it

Keep the identity definition or change the identity settings directly.

## Example

```sql
CREATE TABLE sample (
  id integer GENERATED ALWAYS AS IDENTITY,
  amount integer,
  total integer GENERATED ALWAYS AS (amount * 2) STORED
);
ALTER TABLE sample ALTER COLUMN id DROP DEFAULT;
```

## Related diagnostics

See [ALTER TABLE](../sql-analysis/statements/alter-table.md#column-defaults).
