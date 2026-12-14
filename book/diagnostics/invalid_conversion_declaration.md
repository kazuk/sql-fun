# invalid_conversion_declaration

## Code and severity

Code: `invalid_conversion_declaration`. Severity: Error.

## When it is reported

PostgreSQL schema analysis could not publish a CREATE CONVERSION declaration.
The diagnostic identifies the failing schema, encoding,
duplicate name, or duplicate default encoding pair.

## What analysis knows and does not know

Analysis checks the conversion name and the source and destination encodings.
It records the callback name without resolving it or checking its signature.

## How to address it

Check the creation schema and encoding names. Choose an unused conversion
name. For a default conversion, choose a pair without a default in that schema.

## Example

In PostgreSQL schema analysis, this declaration reports an invalid source
encoding.

```sql
CREATE CONVERSION public.example
    FOR 'unknown_encoding' TO 'UTF8' FROM public.callback;
```

## Related diagnostics

[ownership_target_not_found](ownership_target_not_found.md) can be reported by
an extension membership change that targets an absent conversion. For the
declaration rules and callback analysis limits, see [CREATE CONVERSION].

[CREATE CONVERSION]: ../sql-analysis/statements/create-conversion.md
