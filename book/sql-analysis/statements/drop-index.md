# DROP INDEX

PostgreSQL schema analysis supports the following forms.

```sql
DROP INDEX [ CONCURRENTLY ] [ IF EXISTS ] name [, ...] [ CASCADE | RESTRICT ]
```

Qualify a name with its schema or use the first matching relation on the
search path. A table that hides an index causes an error even with
`IF EXISTS`. That option skips only missing targets. A failed statement
leaves all indexes and their dependencies unchanged. Repeated references to
the same index remove it once.

With the default `RESTRICT`, a foreign key that relies on a standalone
unique index blocks removal. `CASCADE` also removes that foreign key and
keeps both tables. For an index owned by a constraint, drop the constraint
with [ALTER TABLE](alter-table.md) instead. This applies even with `CASCADE`.

`CONCURRENTLY` accepts one index and disallows `CASCADE` and non-temporary partitioned
indexes. Schema analysis models the resulting catalog without executing
transactions or acquiring locks.

Dropping the selected [replica identity](alter-table.md#postgresql-replica-identity)
index clears the selection but keeps the configured `USING INDEX` mode.
Recreating the index does not select it again.

```sql
CREATE TABLE items (id integer NOT NULL);
CREATE UNIQUE INDEX items_key ON items (id);
ALTER TABLE items REPLICA IDENTITY USING INDEX items_key;
DROP INDEX public.items_key;
```
