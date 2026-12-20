# invalid_text_search_parser

## Code and severity

Code: `invalid_text_search_parser`. Severity: Error.

## When it is reported

PostgreSQL analysis rejects a text search parser declaration when its target
schema is invalid or its name is already in use in that schema. It also rejects
the declaration if one of its
callback options is missing, unknown, or invalid.

## What analysis knows and does not know

Analysis checks the exact callback argument and result types in the selected
catalog. A callback omitted from that catalog can still exist on the
database server. Analysis resolves callbacks without running them.

## How to address it

Choose an unused parser name in an existing schema and supply the four
required callbacks. Verify that every callback name resolves to a function
with the required signature. See the
[text search parser declaration rules](../sql-analysis/statements.md#postgresql-text-search-parsers).

## Example

With the PostgreSQL dialect and an existing `public` schema, this statement
reports that the LEXTYPES option requires a function name.

```sql
CREATE TEXT SEARCH PARSER public.example (LEXTYPES = 42);
```

## Related diagnostics

[ownership_target_not_found](ownership_target_not_found.md) can be reported
when an extension membership statement names an absent parser.
[query_deparse](query_deparse.md) can accompany this diagnostic in query
analysis because query SQL rendering does not support parser declarations.
