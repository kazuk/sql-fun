# CREATE CAST

Schema analysis supports PostgreSQL casts declared with `WITH FUNCTION`,
`WITHOUT FUNCTION`, and `WITH INOUT`. Declare the source and target types and
any referenced function before declaring the cast. Subsequent statements can use
the cast in the same direction. The catalog records a direct dependency from
the cast to each named source or target type. For an array endpoint, the
dependency points to the generated array type. A cast declared with
`WITH FUNCTION` also records a direct dependency on the specified function
signature.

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

After a child schema drops an inherited cast, `describe-object` can still
return the parent definition for the old resource ID in the child context.
See [#1687](https://github.com/kazuk/sql-fun/issues/1687).

Use `IF EXISTS` to allow a missing cast or a missing endpoint type. A cast
required by the database system or registered as an extension member cannot be
dropped directly. PostgreSQL uses `RESTRICT` when no drop behavior is specified.
Dropping a cast leaves its implementation function and existing views that used
the conversion available, including with `CASCADE`.

An analyzed expression that uses a function-backed conversion retains the
selected function signature. Dropping and recreating the cast with a different
function affects newly analyzed expressions. Existing expressions keep the
original signature. Shared dependency registration, view adoption, and
`DROP FUNCTION` handling are tracked in [#1547][routine-edges],
[#1546][view-adoption], and [#1185][drop-routine], respectively. References use
the function name and argument types. Tracking references across function
renames or reuse of the same signature across catalog layers is tracked in
[#1557][stable-identity].

For casts involving a type modifier, see the
[size coercion and routine dependency limitation][size-coercion].

[routine-edges]: https://github.com/kazuk/sql-fun/issues/1547
[view-adoption]: https://github.com/kazuk/sql-fun/issues/1546
[drop-routine]: https://github.com/kazuk/sql-fun/issues/1185
[stable-identity]: https://github.com/kazuk/sql-fun/issues/1557
[size-coercion]: ../expressions/types-and-casts.md#size-coercion-and-routine-dependencies
