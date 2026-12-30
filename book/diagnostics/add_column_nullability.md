# `add_column_nullability`

## What causes it

An added PostgreSQL column declares both NULL and NOT NULL, or combines NULL
with an inline PRIMARY KEY. The entire statement leaves the analysis catalog
unchanged. PostgreSQL 15–17 accepts the primary-key form and makes the column
NOT NULL; this analysis limitation is tracked in [#2110](https://github.com/kazuk/sql-fun/issues/2110).

## How to address it

Choose one nullability for the added column. A primary-key column cannot be nullable.

## Example

```sql
ALTER TABLE sample ADD COLUMN id integer PRIMARY KEY NULL;
```

## Related diagnostics

See [ALTER TABLE](../sql-analysis/statements/alter-table.md#adding-columns).
