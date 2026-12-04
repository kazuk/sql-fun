# index_invalid_expression

Code: `index_invalid_expression`. Severity: Error.

An index definition references a system column or uses an expression form
prohibited in its position. For example, a key expression cannot contain
an aggregate or subquery, and INCLUDE accepts column names.

Use a column of the target table or an expression valid in that position.
See [CREATE INDEX](../sql-analysis/statements/create-index.md).
