# primary_key_overrides_null

Code: `primary_key_overrides_null`. Severity: Warning.

PostgreSQL accepts this declaration, but the primary key makes the column
`NOT NULL` despite its explicit `NULL`. The warning does not prevent table
creation; the registered column is `NOT NULL`.

Remove the explicit `NULL` to make the declaration reflect the effective
nullability. See [CREATE TABLE](../sql-analysis/statements/create-table.md#explicit-nullability)
for the PostgreSQL version and constraint forms that accept this combination.
