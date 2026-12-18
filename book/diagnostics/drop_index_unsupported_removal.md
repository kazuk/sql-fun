# drop_index_unsupported_removal

## Code and severity

Code: `drop_index_unsupported_removal`. Severity: Error.

## When it is reported

The drop requires a dependent action that analysis cannot apply.

## How to address it

Review the named dependent and remove it separately if supported.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
