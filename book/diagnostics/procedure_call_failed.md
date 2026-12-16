# procedure_call_failed

## Code and severity

`procedure_call_failed` is an error.

## When it is reported

The target of [CALL](../sql-analysis/statements/call.md) is missing, is a
function, has no compatible signature, or has multiple equally good matches.

## How to address it

Check the schema and procedure name. Supply all required arguments, including
output positions, and use explicit casts to distinguish competing signatures.
Use a function expression to invoke a function.

## Example

```sql
CALL pg_catalog.lower('ABC');
```

`lower` is a function. Use `SELECT pg_catalog.lower('ABC')`.
