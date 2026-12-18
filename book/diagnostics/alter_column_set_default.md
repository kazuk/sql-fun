# `alter_column_set_default`

## What causes it

The default expression is unresolved, prohibited or incompatible with the
column type.

## How to address it

Use a scalar expression assignable to the column type. Avoid column
references, subqueries and aggregate functions.

## Example

```sql
CREATE TABLE sample (
  id integer GENERATED ALWAYS AS IDENTITY,
  amount integer,
  total integer GENERATED ALWAYS AS (amount * 2) STORED
);
ALTER TABLE sample ALTER COLUMN amount SET DEFAULT true;
```

## Related diagnostics

See [ALTER TABLE](../sql-analysis/statements/alter-table.md#column-defaults).
