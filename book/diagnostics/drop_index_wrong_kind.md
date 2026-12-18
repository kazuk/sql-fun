# drop_index_wrong_kind

## Code and severity

Code: `drop_index_wrong_kind`. Severity: Error.

## When it is reported

The first visible relation with this name is not an index.

## How to address it

Qualify the intended index with its schema.
IF EXISTS cannot skip a wrong relation kind.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
