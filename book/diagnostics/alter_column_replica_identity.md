# alter_column_replica_identity

## Code and severity

The code is `alter_column_replica_identity` and the severity is Error.

## When it is reported

The alteration would remove NOT NULL from a key column in the table's current
replica-identity index. Columns included as extra index payload do not have
this restriction.

## How to address it

Keep the index key non-null or change the table's replica identity before
changing the column's nullability.

## Example

```sql
CREATE TABLE t (id integer NOT NULL);
CREATE UNIQUE INDEX t_key ON t (id);
ALTER TABLE t REPLICA IDENTITY USING INDEX t_key;
ALTER TABLE t ALTER COLUMN id DROP NOT NULL;
```

The catalog retains the column's NOT NULL declaration after the rejection.
See the [ALTER TABLE reference](../sql-analysis/statements/alter-table.md#postgresql-replica-identity)
for the supported replica-identity modes.
