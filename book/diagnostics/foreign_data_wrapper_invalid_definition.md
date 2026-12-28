# foreign_data_wrapper_invalid_definition

Code: `foreign_data_wrapper_invalid_definition`. Severity: Error.

sql-fun reports this diagnostic when `CREATE FOREIGN DATA WRAPPER` repeats
a wrapper name, a handler or validator clause, or an option name. Offline
analysis preserves callback identifiers without checking their existence,
signature, or PostgreSQL ABI.

Choose a unique wrapper name in the database and specify each clause and
option once.

See [PostgreSQL utility statements](../sql-analysis/statements.md#other-postgresql-utility-statements).
