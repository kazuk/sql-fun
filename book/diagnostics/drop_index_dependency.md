# drop_index_dependency

## Code and severity

Code: `drop_index_dependency`. Severity: Error.

## When it is reported

A dependent object such as a foreign key prevents removal under RESTRICT.

## How to address it

Remove the dependency first or use CASCADE if you intend to remove it.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
