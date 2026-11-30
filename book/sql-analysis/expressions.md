# Expressions and shared semantic rules

Use these pages for rules shared by statements and clauses:

- [Names and column references](expressions/names.md)
- [Type resolution and casts](expressions/types-and-casts.md)
- [Parameter inference and explicit hints](expressions/parameters.md)
- [Operators and predicates](expressions/operators-and-predicates.md)
- [Function calls](expressions/function-calls.md)
- [CASE, COALESCE, GREATEST and LEAST](expressions/conditional.md)
- [Arrays and rows](expressions/arrays-and-rows.md)
- [COLLATE](expressions/collate.md)

A SQL construct can be legal for its database while its analysis is partial or
unsupported. Each page distinguishes the selected dialect's analyzed behavior
from its support boundaries and links diagnostics actually reported on those
paths. Result type and nullability are static metadata; analysis does not
execute expressions or choose a runtime value.

## SQL/JSON and SQL/XML expressions

PostgreSQL scalar analysis resolves operands of SQL/JSON constructors,
aggregates, predicates, and path queries, and SQL/XML constructors,
predicates, and serialization. An explicit result type such as
`JSON_VALUE(... RETURNING integer)` or `XMLSERIALIZE(... AS varchar)`
supplies the projection type. A query used in `JSON_ARRAY` must
project one column. An empty query can produce SQL NULL on PostgreSQL 17
and 18. PostgreSQL 19 produces an empty array.
Invalid options and operands can report
[query_invalid_document](../diagnostics/query_invalid_document.md).

PostgreSQL evaluates JSON paths and XML content when the expression runs.
Static analysis reports result types and uses conservative nullability
where the document or query results affect it.
sql-fun does not validate the syntax inside JSON path strings
([#1325](https://github.com/kazuk/sql-fun/issues/1325)).
See [JSON_TABLE](clauses/from.md#document-table-sources) and
[XMLTABLE](clauses/from.md#xmltable) for document table output columns.

## SQLite literals

SQLite BLOB literals use `X'…'` or `x'…'` with pairs of hexadecimal digits.
`X''` represents an empty BLOB. Expression analysis preserves the bytes and
reports a non-null BLOB type when the literal is projected directly. Odd-length
payloads and non-hexadecimal characters produce syntax errors.

## SQLite literal limitations

Keyword-valued PRAGMA settings, such as `PRAGMA foreign_keys = ON` and
`PRAGMA journal_mode = DELETE`, lack value analysis
([#498](https://github.com/kazuk/sql-fun/issues/498)). PRAGMA statements are
separately [unsupported as statements](statements.md#unimplemented-sqlite-and-turso-statement-analysis);
recognizing a keyword value does not make those settings effective in later
analysis. This limitation does not imply that all SQL value expressions or
other supported literals are unavailable.
