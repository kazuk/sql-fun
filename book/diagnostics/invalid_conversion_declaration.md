# invalid_conversion_declaration

Code: `invalid_conversion_declaration`. Severity: Error.

PostgreSQL schema analysis rejected a [CREATE CONVERSION] declaration. Check
the creation schema, encoding names, and callback signature. Choose an unused
conversion name and, for a default conversion, a pair without a default in the
same schema.

[CREATE CONVERSION]: ../sql-analysis/statements/create-conversion.md
