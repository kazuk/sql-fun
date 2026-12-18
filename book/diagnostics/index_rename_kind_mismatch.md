# index_rename_kind_mismatch

## Code and severity

Code `index_rename_kind_mismatch` has default severity Warning.

## When it is reported

An `ALTER INDEX ... RENAME TO` statement resolves to a supported relation
of another kind. This also applies with `IF EXISTS`.

## What analysis knows and does not know

The diagnostic identifies the resolved name and kind. PostgreSQL permits
the rename. The warning alone leaves the rename effective, so subsequent
statements must use the new name. A separate destination conflict prevents
the change.

## How to address it

Use the ALTER command for the intended object kind. If you meant to rename
an index, check the schema and qualify the index name.

## Example

```sql
CREATE TABLE items (id integer);
ALTER INDEX items RENAME TO products;
SELECT id FROM products;
```

Use `ALTER TABLE items RENAME TO products` to make the table rename explicit.

## Related diagnostics

[conflicting_creation](conflicting_creation.md) reports an occupied destination.

See [SQL Analysis Configuration](../analysis-configuration.md#postgresql-alter-index-rename)
to change the reported severity.
