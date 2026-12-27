# Tablespace

Use the resource ID returned by `sql-fun list-object --kind tablespace`
with `sql-fun describe-object`.

A tablespace description shows whether it is builtin and reports the owner,
server-side location and storage options retained during schema analysis.
A session-dependent owner is shown as a SQL keyword such as `CURRENT_USER`.
The owner or location can be absent when that attribute is unavailable in
the catalog input.

The dependents list shows tables, indexes and materialized views placed in
this tablespace. A member description links to the tablespace in its
dependencies.

For the supported SQL statements, see
[CREATE, ALTER and DROP TABLESPACE](../../sql-analysis/statements/tablespaces.md).
