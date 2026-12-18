# drop_schema_unsupported_removal

## Code and severity

Code: `drop_schema_unsupported_removal`. Severity: Error.

## When it is reported

The deletion plan includes a protected object or an action analysis cannot
apply.

## What analysis knows and does not know

Analysis checks the selected catalog and its recorded dependencies.
The whole statement leaves the catalog unchanged.

## How to address it

Exclude protected schemas and check the dependencies of the remaining targets.

## Example

Given an empty schema named sibling, a schema named "Old.Schema" containing
a table and no schema named retired, analyze the following PostgreSQL statement.

```sql
DROP SCHEMA pg_toast CASCADE;
```

## Related diagnostics

See [DROP SCHEMA](../sql-analysis/statements/drop-schema.md#diagnostics).
