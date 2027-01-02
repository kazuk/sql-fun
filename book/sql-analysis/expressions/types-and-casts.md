# Type resolution and casts

## Overview

An explicit SQL cast establishes the result type of its operand. PostgreSQL
resolves named target types using the explicitly selected catalog and search
path, then checks supported explicit conversions. Implicit conversions used by
operators, functions, common-type expressions and assignments follow their own
applicability rules; an available explicit cast does not make it implicit.

```sql
SELECT CAST(1 AS bigint) AS widened, ARRAY[]::integer[] AS empty_values
```

A result cast on an unresolved parameter can admit several source types. It is
not an explicit client input type hint; see [parameters](parameters.md).
Anonymous rows can be coerced positionally to compatible named row targets,
without requiring an ordinary named cast entry for the anonymous row. Array
casts retain array identity and can supply an element target to empty or nested
[ARRAY constructors](arrays-and-rows.md).

For an explicit cast between enum array columns, PostgreSQL uses a declared
cast between the array types when one exists. Otherwise it can apply a
project-schema cast between the enum types to each element. The element
cast's declaration also determines whether the element-wise conversion is
available for assignments or implicit coercion. With an element-wise
conversion, a non-NULL input array remains non-NULL even when the conversion
produces NULL elements. A function that casts the whole array can make the
result column nullable.

With PostgreSQL 18 and 19 catalogs, an explicit cast from `jsonb` to
`smallint`, `integer` or `bigint` retains its integer result type and
is reported as nullable, even for a non-NULL operand. PostgreSQL can
convert the JSON value `null` to SQL NULL in these casts. PostgreSQL 17
and earlier raise a runtime error for that JSON value.

An implicit conversion defined by a PostgreSQL cast function can return SQL NULL
from a non-NULL input. For example, a CASE arm with such a conversion can make
the result column nullable while keeping the selected target type. Applying
the conversion to array elements preserves a non-NULL outer array even when
some converted elements are NULL.

[CASE, COALESCE, GREATEST and LEAST](conditional.md) and ARRAY list constructors
select common types using PostgreSQL categories, preferred-type facts and
implicit conversions. Unknown SQL literals and unresolved client inputs are
different: all-unknown literals select text as the common scalar or array
element type in these operations. Results depending on unknown input types
may remain undetermined.

### Declaration type modifiers

Declaration modifiers such as length and precision do not define distinct named
types. Record-returning [FROM function
definitions](../clauses/from.md#record-returning-functions) own the builtin
length, numeric precision/scale and time/interval rules, including invalid
arguments, clamping and unvalidated extension modifiers. Declaration modifiers
are not accepted in [client input
hints](parameters.md).

### Size coercion and routine dependencies

PostgreSQL can invoke a size coercion function when converting a value to a
type with a modifier, such as a length or precision. This can also occur for
array elements or when converting to a domain with a modified base type.
sql-fun does not determine whether PostgreSQL selects a size coercion, so its
dependency analysis does not detect references to functions invoked by that
step. For example, a view that casts a column to the same user-defined type
with a length modifier can depend on a size coercion function in PostgreSQL.
Analysis in sql-fun can miss this dependency.

sql-fun retains declaration modifiers and validates them where supported.
Those checks describe the declared type.

## OID alias literals

A PostgreSQL string literal cast to an OID alias can reference an object in the
selected analysis catalog. Schema-scoped names accept schema qualification and
quoted identifiers. Unqualified names use the selected search path.

- `regclass` resolves a relation name.
- `regproc` and `regoper` resolve a name with one visible routine or operator
  overload. `regprocedure` and `regoperator` use the exact input types written in
  the signature. Write `NONE` for the left operand of a prefix operator.
- `regtype` resolves a type name, including array spelling. Type modifiers are
  validated where supported and do not change the referenced type identity.
- `regcollation` resolves a collation in the selected catalog.
  `regdictionary` resolves dictionaries recorded in the loaded schema.
- `regnamespace` resolves schema names in the selected catalog. The bundled
  PostgreSQL catalogs include `pg_catalog`, `pg_toast`, and `information_schema`.
  A search path entry alone leaves a name such as `public` unresolved.
  For a schema declared with `CREATE SCHEMA "App.Data"`, use
  `'"App.Data"'::regnamespace` to preserve the case and literal dot.
  `regrole` recognizes roles supplied by the selected analysis environment.
  With a PostgreSQL 19 catalog, `regdatabase` recognizes explicitly configured
  database names.

A resolved `regdictionary` literal in a stored view depends on the referenced
dictionary. The view keeps that dependency if the dictionary's schema is renamed
and another dictionary is created under the original qualified name.
`DROP EXTENSION ... RESTRICT` rejects a drop that would remove the referenced
dictionary. `DROP EXTENSION ... CASCADE` also removes the dependent view.

```sql
SELECT 'public."Item List"'::regclass,
       'public.lookup(integer)'::regprocedure,
       '=(integer,integer)'::regoperator,
       'integer[]'::regtype;
```

SQL NULL, numeric OIDs, and runtime expression values leave the object
reference unresolved. Names absent from the selected catalog also remain
unresolved, including builtin dictionaries absent from the catalog.
An unvalidated type modifier in a type literal or routine or
operator signature leaves the object reference unresolved. Catalog coverage
gaps are tracked in [#1557](https://github.com/kazuk/sql-fun/issues/1557).

A static name such as `'pg_catalog.english'::regconfig` binds to the visible
text search configuration. A stored view retains that dependency. Numeric
input is checked for syntax and range only. It never establishes a dependency,
even if the number happens to identify a configuration in PostgreSQL.

Table, view, materialized view, sequence, and index bindings retain catalog
identities across supported renames. A stored `regclass` reference follows an
index when it moves to another schema. Dropping the index and creating another
with the same name does not redirect the reference to the new index.

A stored `regclass` reference to the backing relation of a standalone composite
type follows the type through `ALTER TYPE ... RENAME TO`. If you drop the type
and create another with the same name, the reference still identifies the
original relation. Use `regtype` to refer to the type itself.

Routine references are bound by qualified name and input signature.
After a rename, these name-based references can become stale.
If a later catalog layer reuses the old name or signature, the retained
identity can match the replacement. These limits and remaining OID alias
coverage are tracked in [#1557](https://github.com/kazuk/sql-fun/issues/1557).

## Dialect and engine-specific behavior

SQLite CAST interprets the declared name using SQLite affinity rules, without
requiring a PostgreSQL cast declaration. This does not provide complete SQLite
function and operator type-affinity analysis or runtime constraint validation.
PostgreSQL named types, domains and catalog conversions are not silently applied
to SQLite expressions. Names must be resolved in the configured analysis
context; analysis does not query a live database for missing types.

## Diagnostics

- [explicit_cast_not_defined]: a known PostgreSQL source and target lack the
required explicit conversion.
- [implicit_cast_not_found]: a known expression cannot satisfy an implicit
target conversion.
- [invalid_oid_alias_literal]: a PostgreSQL OID alias cast contains a malformed
literal or an out-of-range numeric OID.
- [parameter_constraint]: an unresolved cast target or incompatible joint
parameter requirements prevent analysis.
- [table_function_invalid_typmod]: a builtin modifier in a table-function output
declaration is invalid.

[explicit_cast_not_defined]: ../../diagnostics/explicit_cast_not_defined.md
[implicit_cast_not_found]: ../../diagnostics/implicit_cast_not_found.md
[invalid_oid_alias_literal]: ../../diagnostics/invalid_oid_alias_literal.md
[parameter_constraint]: ../../diagnostics/parameter_constraint.md
[table_function_invalid_typmod]: ../../diagnostics/table_function_invalid_typmod.md

Declaration owners also report missing type names, such as
[column_type_not_found](../../diagnostics/column_type_not_found.md). This code
does not replace the expression cast-target diagnostic above.
