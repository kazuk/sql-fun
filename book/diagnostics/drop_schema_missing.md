# drop_schema_missing

## Code and severity

Code: `drop_schema_missing`. Severity: Error.

## When it is reported

A required schema does not exist in the selected catalog.

## What analysis knows and does not know

Analysis checks the selected catalog and its recorded dependencies.
The whole statement leaves the catalog unchanged.

## How to address it

Check the spelling and quoting or use IF EXISTS to skip absent names.

## Example

Given an empty schema named sibling, a schema named "Old.Schema" containing
a table and no schema named retired, analyze the following PostgreSQL statement.

```sql
DROP SCHEMA sibling, retired CASCADE;
```

## Related diagnostics

See [DROP SCHEMA](../sql-analysis/statements/drop-schema.md#diagnostics).
