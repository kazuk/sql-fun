# query_predicate_type

Code: `query_predicate_type`. Severity: Error.

A PostgreSQL SELECT WHERE, HAVING, or JOIN ON operand has a type that cannot
be implicitly converted to boolean.

```sql
SELECT 1 WHERE 1;
```

Use a boolean expression such as `WHERE 1 = 1`, or supply an explicit cast if
PostgreSQL supports a cast for the operand type and the conversion is intended.
