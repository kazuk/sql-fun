# CREATE, ALTER and DROP TABLESPACE

sql-fun analyzes PostgreSQL tablespace definitions in schema input.
`CREATE TABLESPACE` records the name, declared location, owner and storage
options. Tablespace names are cluster-wide and have no schema qualification.
The PostgreSQL catalog includes `pg_default` and `pg_global`.

`ALTER TABLESPACE` supports `RENAME TO`, `OWNER TO`, `SET` and `RESET`.
A rename preserves the tablespace's identity and releases its previous name.

## Placement

A table, materialized view, or index with an explicit `TABLESPACE` clause
must reference a tablespace in the input catalog. Declare user-defined
tablespaces in the schema input before referencing them. The catalog keeps
the placement when the tablespace or its member is renamed.

Without a clause, sql-fun uses a placement inherited from a partitioned
parent where applicable, or the default set by the schema input. A
`default_tablespace` setting that names an existing tablespace applies
to subsequent permanent relations. For temporary relations, a single
tablespace named by `temp_tablespaces` is used. PostgreSQL can also select
from a list of temporary tablespaces at execution. Static analysis uses
the database default for that case ([#1821](https://github.com/kazuk/sql-fun/issues/1821)).

The analysis uses `pg_default` as the database default. This can differ
from a database whose default tablespace was configured on the server
outside the schema input.

For partitioned tables, `ALTER TABLE ... SET TABLESPACE` changes the placement
used for future partitions. Existing partitions retain their placement.
Moving the parent to `pg_default` restores the database-default behavior for
future partitions. Moving a partitioned index changes the placement used for
future partition indexes without moving existing partition indexes.

## DROP TABLESPACE

`DROP TABLESPACE` rejects a tablespace with registered members.
`IF EXISTS` allows the target to be absent. PostgreSQL checks live storage
and objects in other databases at execution.
