# drop_schema_dependency

## Code and severity

Code: `drop_schema_dependency`. Severity: Error.

## When it is reported

A dependency blocks the drop, for example a table inside a schema under
RESTRICT.

## What analysis knows and does not know

Analysis checks the selected catalog and its recorded dependencies.
The whole statement leaves the catalog unchanged.

## How to address it

Remove the dependency first or use CASCADE if you intend to remove dependent
objects. An extension member must first be detached or removed with its
extension.

## Example

Given an empty schema named sibling, a schema named "Old.Schema" containing
a table and no schema named retired, analyze the following PostgreSQL statement.

```sql
DROP SCHEMA sibling, "Old.Schema";
```

## Related diagnostics

See [DROP SCHEMA](../sql-analysis/statements/drop-schema.md#diagnostics).
