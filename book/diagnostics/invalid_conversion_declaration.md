# invalid_conversion_declaration

## Code and severity

Code: `invalid_conversion_declaration`. Severity: Error.

## When it is reported

PostgreSQL schema analysis could not publish a CREATE CONVERSION declaration.
The diagnostic identifies the failing schema, encoding, conversion function,
duplicate name, or duplicate default encoding pair.

## What analysis knows and does not know

Analysis checks names, encodings and the exact function signature in the
selected catalog. PostgreSQL also invokes the conversion function to check
whether it accepts the pair. A callback missing from the selected analysis
catalog may still exist on the database server.

## How to address it

Check the creation schema and encoding names. Use a declared function with the
required argument types and an integer return type. Choose an unused conversion
name. For a default conversion, choose a pair without a default in that schema.

## Example

In PostgreSQL schema analysis, this declaration reports an invalid source
encoding. The check precedes validation of the function's return type.

```sql
CREATE CONVERSION public.example
    FOR 'unknown_encoding' TO 'UTF8' FROM public.callback;
```

## Related diagnostics

[ownership_target_not_found](ownership_target_not_found.md) can be reported by
an extension membership change that targets an absent conversion. For the
declaration rules and shipped-catalog limits, see [CREATE CONVERSION].

[CREATE CONVERSION]: ../sql-analysis/statements/create-conversion.md
