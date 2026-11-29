# query_invalid_document

## Code and severity

Code: `query_invalid_document`. Severity: Error.

## When it is reported

An SQL/JSON or SQL/XML scalar expression, JSON_TABLE, or XMLTABLE violates a
static requirement for its options or operands. An explicit JSON output
encoding requires a `bytea` result. A JSON path `DEFAULT` expression cannot
reference a column. An XMLTABLE declaration can specify at most one DEFAULT
namespace and at most one FOR ORDINALITY column.

## What analysis knows

The analyzer can still report result-column metadata when the result type
is known. PostgreSQL evaluates document content at runtime.

## Example

```sql
SELECT JSON_ARRAY(1 RETURNING text FORMAT JSON ENCODING UTF8);
```

Remove the encoding clause for text output, or use `RETURNING bytea` to
request encoded bytes.
