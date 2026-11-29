# query_window_aggregate_order

## Code and severity

Code: `query_window_aggregate_order`. Severity: Error.

## When it is reported

A PostgreSQL aggregate call supplies both an argument-level `ORDER BY`
and an `OVER` clause.

## Example

```sql
SELECT JSON_ARRAYAGG(x ORDER BY x) OVER ()
FROM (VALUES (1), (2)) AS v(x);
```

Use an ordinary aggregate to order its inputs, or specify ordering in the
window definition when window ordering is intended. Window ordering can also
affect the window frame.
