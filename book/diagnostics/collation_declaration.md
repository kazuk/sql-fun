# collation_declaration

## Code and severity

Code: `collation_declaration`. Severity: Error.

## When it is reported

A PostgreSQL collation name or declaration violates a SQL-level rule, such as
specifying both LOCALE and LC_CTYPE.

## What analysis knows and does not know

The declaration is rejected. Analysis does not check installed locales or
provider libraries.

## How to address it

Check the target schema and the options in [CREATE COLLATION](../sql-analysis/statements/collation.md).
In this example, remove LC_CTYPE because LOCALE already specifies it.

## Example

```sql
CREATE COLLATION public.example (locale = 'C', lc_ctype = 'C');
```

## Related diagnostics

[collation_not_found](collation_not_found.md) reports a missing definition.
