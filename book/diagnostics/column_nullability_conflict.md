# column_nullability_conflict

Code: `column_nullability_conflict`. Severity: Error.

PostgreSQL rejects a column with both explicit `NULL` and `NOT NULL`. On
PostgreSQL 18 and later, an inline `PRIMARY KEY` also conflicts with explicit
`NULL`. The table is not created.

Remove the contradictory declaration. Use `NOT NULL` or `PRIMARY KEY` when
the column must not contain nulls.

See [CREATE TABLE](../sql-analysis/statements/create-table.md#explicit-nullability).
