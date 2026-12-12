# extension_not_found

## Code and severity

Code: `extension_not_found`. Severity: Error.

## When it is reported

A PostgreSQL DROP EXTENSION without IF EXISTS names an extension absent from
the selected analysis catalog.

## What analysis knows and does not know

The catalog lookup uses the extension's database-wide name. An absent target
prevents every removal in the statement.

## How to address it

Check the selected catalog and the extension name. Use IF EXISTS if the drop
should skip absent extensions.

## Example

With a PostgreSQL catalog that has no extension named `reporting`, analyze:

```sql
DROP EXTENSION reporting;
```

## Related diagnostics

[drop_extension_dependency](drop_extension_dependency.md) reports a dependency
that blocks removal of an extension present in the catalog.
