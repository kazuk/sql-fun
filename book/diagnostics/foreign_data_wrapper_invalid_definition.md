# foreign_data_wrapper_invalid_definition

Code: `foreign_data_wrapper_invalid_definition`. Severity: Error.

sql-fun reports this diagnostic when `CREATE FOREIGN DATA WRAPPER` repeats
a wrapper name, a handler or validator clause, or an option name, or when
it cannot resolve a validator function with input arguments `text[], oid`.
A database-qualified validator must refer to the local database. The
validator return type is unrestricted. Offline analysis preserves the
handler name without checking its existence or signature.

Choose a unique wrapper name in the database, specify each clause and option
once, and check the validator declaration and active search path. Use a
schema-qualified validator name to select a particular schema.

See [PostgreSQL utility statements](../sql-analysis/statements.md#other-postgresql-utility-statements).
