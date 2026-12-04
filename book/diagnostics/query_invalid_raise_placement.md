# query_invalid_raise_placement

## Code and severity

Code: `query_invalid_raise_placement`. Severity: Error.

## When it is reported

A SQLite statement uses `RAISE` outside a trigger program.

## How to address it

Use `RAISE` in a SQLite trigger's WHEN expression or command body.

## Example

The following standalone SQLite query reports this diagnostic.

```sql
SELECT RAISE(IGNORE);
```
