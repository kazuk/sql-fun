# CREATE CAST

Schema analysis supports PostgreSQL casts declared with `WITH FUNCTION`,
`WITHOUT FUNCTION`, and `WITH INOUT`. Declare the source and target types and
any referenced function before declaring the cast. Subsequent statements can use
the cast in the same direction. The catalog records a direct dependency from
the cast to each named source or target type. For an array endpoint, the
dependency points to the generated array type.

- A cast with no context clause is available in explicit cast expressions.
- `AS ASSIGNMENT` also permits conversion when assigning a value to a column.
- `AS IMPLICIT` also permits conversion during expression and routine resolution.

For `WITHOUT FUNCTION`, sql-fun reports
[`unverified_binary_cast_compatibility`][binary-cast-warning]. Later statements
can use the cast according to its declared context. PostgreSQL checks physical
compatibility when executing the declaration.

[binary-cast-warning]: ../../diagnostics/unverified_binary_cast_compatibility.md

A cast declared on a domain is recorded for duplicate detection. Subsequent
coercion follows the domain's base type, and analysis reports a warning.

An explicit cast using a schema-declared `WITH FUNCTION` conversion has
nullable result metadata, even for a non-null operand. PostgreSQL skips a
`STRICT` function and returns NULL for a NULL argument. The function can
still return NULL for a non-null argument. When converting array elements
individually, a non-null array can contain NULL elements.

## DROP CAST

`DROP CAST (source_type AS target_type)` removes the declared conversion in
that direction from the analysis catalog. The reverse conversion, when
declared separately, is still available. Later statements use the updated cast
catalog. A migration can declare the same conversion again after dropping it.

Use `IF EXISTS` to allow a missing cast or a missing endpoint type. A cast
required by the database system or registered as an extension member cannot be
dropped directly. PostgreSQL uses `RESTRICT` when no drop behavior is specified.
Dropping a cast leaves its implementation function and existing views that used
the conversion available, including with `CASCADE`.
