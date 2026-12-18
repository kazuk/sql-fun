# drop_index_cross_database

## Code and severity

Code: `drop_index_cross_database`. Severity: Error.

## When it is reported

The database qualifier does not identify the selected database.

## How to address it

Check the connection and database qualifier.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
