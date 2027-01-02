# drop_conversion_dependency

Code: `drop_conversion_dependency`. Severity: Error.

A dependency prevents `DROP CONVERSION` from removing the conversion. For
example, if an extension owns the conversion, detach it with
`ALTER EXTENSION … DROP CONVERSION` before dropping it separately.

See [CREATE and DROP CONVERSION](../sql-analysis/statements/create-conversion.md).
