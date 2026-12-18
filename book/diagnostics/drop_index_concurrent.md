# drop_index_concurrent

## Code and severity

Code: `drop_index_concurrent`. Severity: Error.

## When it is reported

CONCURRENTLY was combined with CASCADE, multiple targets, or a
non-temporary partitioned index.

## How to address it

Drop one eligible index at a time or omit CONCURRENTLY.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
