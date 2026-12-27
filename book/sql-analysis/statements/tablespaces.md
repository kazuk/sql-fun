# CREATE, ALTER and DROP TABLESPACE

sql-fun analyzes PostgreSQL tablespace definitions in schema input.
`CREATE TABLESPACE` records the name, declared location, owner and storage
options. Tablespace names are cluster-wide and have no schema qualification.
The PostgreSQL catalog includes `pg_default` and `pg_global`.

`ALTER TABLESPACE` supports `RENAME TO`, `OWNER TO`, `SET` and `RESET`.
A rename preserves the tablespace's identity and releases its previous name.

`DROP TABLESPACE` removes the definition from the analysis catalog.
`IF EXISTS` allows the target to be absent. Placement and the resulting
membership checks for `DROP TABLESPACE` are tracked in
[#1821](https://github.com/kazuk/sql-fun/issues/1821).
PostgreSQL performs checks involving live storage and other databases at execution.
