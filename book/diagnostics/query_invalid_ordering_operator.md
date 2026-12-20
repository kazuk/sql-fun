# query_invalid_ordering_operator

## Code and severity

Code: `query_invalid_ordering_operator`. Severity: Error.

## When it is reported

The operator selected for PostgreSQL `ORDER BY ... USING` cannot sort the key.

## What analysis knows and does not know

Analysis checks the selected overload against the supplied catalog once the
key type is known. An unresolved key or operator does not trigger this error.

## How to address it

Use `ASC` or `DESC` for ordinary sorting. For custom ordering, check that the
operator accepts the key without changing its binary representation. It must
also be a
less-than or greater-than member of a B-tree family with matching equality.

## Example

```sql
SELECT 1 AS k ORDER BY k USING =;
```

Equality can identify ties but cannot put the integers in order. Replace
`USING =` with `USING <` for ascending order.

## Related diagnostics

[query_reference_not_found](query_reference_not_found.md) reports an operator
name that could not be resolved.
