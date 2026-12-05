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

Use an existing relation of the kind accepted by the ALTER statement. For
`USING INDEX` on a table, choose a unique, non-deferrable index on the same table
with no predicate or expression keys. Each key column must be marked NOT NULL.
Materialized-view query nullability does not establish that constraint. See
[ALTER TABLE](../sql-analysis/statements/alter-table.md#postgresql-replica-identity)
and [ALTER VIEW](../sql-analysis/statements/alter-view.md#postgresql-materialized-view-replica-identity).

## Example

```sql
CREATE TABLE t (id integer UNIQUE);
ALTER TABLE t REPLICA IDENTITY USING INDEX t_id_key;
```

The key is nullable. Declare the column NOT NULL to make the index eligible.
