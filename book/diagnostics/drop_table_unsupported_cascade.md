# drop_table_unsupported_cascade

## Code and severity

Code: `drop_table_unsupported_cascade`. Severity: Error.

## When it is reported

The dependency closure requires a catalog removal that schema analysis does not
implement. The catalog remains unchanged.

## How to address it

See the [DROP TABLE reference](../sql-analysis/statements/drop-table.md) for the
tracked limitations. Supply an analyzed schema that reflects the intended
post-drop definitions if you need to analyze queries against that schema.
