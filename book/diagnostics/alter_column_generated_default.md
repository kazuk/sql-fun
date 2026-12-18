# `alter_column_generated_default`

## What causes it

SET DEFAULT and DROP DEFAULT cannot change a generated column.

## How to address it

Use an ordinary column for a default value.

## Example

```sql
CREATE TABLE sample (
  id integer GENERATED ALWAYS AS IDENTITY,
  amount integer,
  total integer GENERATED ALWAYS AS (amount * 2) STORED
);
ALTER TABLE sample ALTER COLUMN total SET DEFAULT 0;
```

## Related diagnostics

See [ALTER TABLE](../sql-analysis/statements/alter-table.md#column-defaults).
