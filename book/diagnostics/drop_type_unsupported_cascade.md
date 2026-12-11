# drop_type_unsupported_cascade

## Code and severity

Code: `drop_type_unsupported_cascade`. Severity: Error.

## When it is reported

A `DROP TYPE` or `DROP DOMAIN` cascade requires a catalog removal that schema
analysis does not yet support. The drop leaves the schema unchanged.

## How to address it

See the [named type removal reference](../sql-analysis/statements/create-type.md)
for the supported removals. To analyze queries against the schema after the
drop, supply schema definitions that reflect the intended result.
