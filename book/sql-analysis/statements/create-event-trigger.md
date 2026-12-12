# CREATE EVENT TRIGGER

## PostgreSQL

A schema file or extension script can declare an event trigger using a
function in the analysis catalog. The function must have exactly zero input
arguments and return the built-in `pg_catalog.event_trigger` type. A qualified
name selects a schema. An unqualified name follows the search path.

```sql
CREATE EVENT TRIGGER audit_table_ddl
    ON ddl_command_end WHEN TAG IN ('CREATE TABLE', 'ALTER TABLE')
    EXECUTE FUNCTION public.audit_ddl();
```

Trigger names are unique within the database. Analysis recognizes
`ddl_command_start`, `ddl_command_end`, `sql_drop`, and `table_rewrite`.
PostgreSQL 17 and later also allow `login`, which cannot have a tag filter.

The DDL and `sql_drop` events accept command tags eligible for event triggers
in the selected PostgreSQL version. `table_rewrite` accepts
`ALTER MATERIALIZED VIEW`, `ALTER TABLE`, and `ALTER TYPE`. A declaration can
use one `WHEN TAG IN (...)` clause. Tag matching is case-insensitive and
repeated tag values are accepted. A rejected declaration reports
[trigger_invalid_definition] and leaves the catalog unchanged.

`ALTER EXTENSION … ADD EVENT TRIGGER` attaches a trigger by its exact name.
`ALTER EXTENSION … DROP EVENT TRIGGER` detaches it and preserves the declaration.
A [drop of its owning extension] removes the trigger from subsequent analysis.
Routine removal through `DROP FUNCTION` is tracked in [#1185][drop-function].
Standalone `ALTER EVENT TRIGGER` and `DROP EVENT TRIGGER` are tracked in
[#1571][standalone-ddl].

Schema analysis retains the event, tag filter and function binding. PostgreSQL
checks the creator's privileges and executes event trigger functions at runtime.

[drop of its owning extension]: drop-extension.md
[trigger_invalid_definition]: ../../diagnostics/trigger_invalid_definition.md
[drop-function]: https://github.com/kazuk/sql-fun/issues/1185
[standalone-ddl]: https://github.com/kazuk/sql-fun/issues/1571
