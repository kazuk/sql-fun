# drop_index_missing

## Code and severity

Code: `drop_index_missing`. Severity: Error.

## When it is reported

No visible relation matches the requested index name.

## How to address it

Check the schema and spelling or use IF EXISTS to allow absence.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
