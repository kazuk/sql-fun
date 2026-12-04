# replica_identity_invalid

## Code and severity

The code is `replica_identity_invalid` and the severity is Error.

## When it is reported

The target is missing or unsuitable, the named index does not meet PostgreSQL's
replica-identity requirements, or the requested form has an analysis limitation.

## What analysis knows

The rejected statement leaves the catalog unchanged. The diagnostic identifies
the target or index and gives the reason.

## How to address it

Use an existing table and, for USING INDEX, choose a unique, non-deferrable
index on that table with no predicate or expression keys. Each key column must
be marked NOT NULL. See the [ALTER TABLE reference](../sql-analysis/statements/alter-table.md#postgresql-replica-identity)
for supported forms and analysis limitations.

## Example

```sql
CREATE TABLE t (id integer UNIQUE);
ALTER TABLE t REPLICA IDENTITY USING INDEX t_id_key;
```

The key is nullable. Declare the column NOT NULL to make the index eligible.
