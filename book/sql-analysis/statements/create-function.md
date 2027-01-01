# CREATE FUNCTION / CREATE PROCEDURE

## Overview

PostgreSQL routine declarations populate overload metadata for later
[function-call](../expressions/function-calls.md) analysis. Supported
declarations describe parameter names and modes, input/output types, default
expressions, scalar or set-returning results, and explicit strictness. STRICT
and RETURNS NULL ON NULL INPUT mark strict calls; CALLED ON NULL INPUT does not.
OUT/INOUT/TABLE outputs can determine an omitted return declaration; procedures
have no function result type. Invoke procedures with [CALL](call.md).

When enabled, the [identifier length lint](../../diagnostics/long_identifier.md)
checks routine parameter names, including OUT parameters and RETURNS TABLE
column names.

```sql
CREATE FUNCTION public.identity_integer(value integer)
RETURNS integer LANGUAGE sql STRICT AS 'SELECT value';
```

Routine signatures participate in their own overload namespace and supported OR
REPLACE behavior. Recognized SQL bodies and language/options are not
automatically validated or executed during declaration analysis. A declared
trigger function's metadata can be used by [CREATE TRIGGER](triggers.md); body
text is not evidence of trigger correctness.

## Dialect and engine-specific behavior

This is PostgreSQL routine-catalog analysis, including supported procedure
declaration metadata. SQLite registered runtime functions and affinity are a
separate contract; PostgreSQL CREATE FUNCTION support does not install or
analyze a SQLite extension function. Concrete signatures are usable where
implemented; unresolved polymorphic call signatures retain the limitations
described at the function-call page. Missing result/parameter facts do not prove
that every valid routine declaration is rejected or fully checked.

### Builtin array type names

Function signatures can use PostgreSQL's builtin array catalog names. For
example, `_text` and `pg_catalog._text` denote the same type as `text[]`
when they resolve to the array in `pg_catalog`. Unqualified names follow the
configured search path. This lookup requires builtin catalog data that includes
the array names, such as the updated bundled catalogs. Bracket notation
continues to work with older catalog data.

### Implicit shell types

For PostgreSQL schema and extension analysis, a `LANGUAGE C` or
`LANGUAGE internal` function can introduce a missing return type as a shell.
The shell is registered with the function. A qualified return name selects its
schema. An unqualified name uses the current creation schema, even if the
function is declared in another schema. An existing scalar shell is reused.
The parameter types must already resolve when the function is declared.

On PostgreSQL 15–18, this also applies to `SETOF` and unresolved array return
declarations such as `RETURNS missing_type[]`. The array fallback registers a
shell named `missing_type`, and the function's return type refers to that
shell. An existing array type resolves normally. An existing shell with the
same name in the creation schema conflicts with the array fallback.
Starting with PostgreSQL 19, an unresolved array return type such as
`pg_catalog.internal[]` is reported as missing with
[`invalid_function_signature`](../../diagnostics/invalid_function_signature.md).
A missing scalar return type can still introduce a shell.

A later [CREATE TYPE](create-type.md) can complete the shell used by the
type's input and output routines. Failed function declarations in this path
leave existing catalog entries intact.

### Custom aggregates

Schema analysis can register ordinary PostgreSQL `CREATE AGGREGATE`
declarations with fixed input arguments and the options used by
`named_sum`, `citext` and `intagg`. The aggregate's result type comes
from `STYPE` or from `FINALFUNC` when supplied.

Schema analysis stops at aggregate declarations whose argument form or options
are outside this supported subset, including `FINALFUNC_EXTRA` in project
schemas and extension scripts. See
[#987](https://github.com/kazuk/sql-fun/issues/987) for the ordinary aggregate
implementation.
Semantic support for custom ordered-set and hypothetical-set aggregates, including
`WITHIN GROUP` call analysis, is tracked in
[#1256](https://github.com/kazuk/sql-fun/issues/1256).

`DROP AGGREGATE` currently terminates schema analysis instead of removing
the declaration ([#2105](https://github.com/kazuk/sql-fun/issues/2105)).

### Declaration validation gaps

Routine declaration analysis is incomplete
([#640](https://github.com/kazuk/sql-fun/issues/640)). It retains overload
metadata but does not validate SQL body references/statements or all retained
language and routine options. For example, a type referenced only in a
SQL-standard `RETURN` or `BEGIN ATOMIC` body does not appear in the catalog's
routine dependencies. Body binding is tracked in
[#567](https://github.com/kazuk/sql-fun/issues/567).
Constructing that metadata does not establish
complete agreement between explicit return declarations and output-parameter
result shapes. Lack of sql-fun body validation does not determine when
PostgreSQL validates a language-specific body.

## Diagnostics

- [invalid_function_signature](../../diagnostics/invalid_function_signature.md)
  reports unresolved declared parameter and return types, including unresolved
  column type references written with `%TYPE`. The declaration leaves the
  routine catalog unchanged. The implicit shell rules above apply to eligible
  return declarations.
- [conflicting_creation](../../diagnostics/conflicting_creation.md): a routine
  signature conflicts with an existing routine identity or replacement kind.

Defaults use shared expression diagnostics.

A PostgreSQL routine can also depend on named types referenced in parameter
defaults. For example, a default that casts a value to a named array type
can prevent a drop of the element type under `RESTRICT`.

## ALTER FUNCTION

`ALTER FUNCTION f() RENAME TO g;` renames the zero-input overload in its
current schema. Later statements can call `g()`. Other overloads of `f`
and `g` keep their names. If a routine already has the destination name
and input signature in that schema, sql-fun reports
[`conflicting_creation`](../../diagnostics/conflicting_creation.md)
and leaves both definitions unchanged.

Previously resolved routine references and dependencies can become stale
after a rename or point to a different routine if the old name and signature
are reused. See [#1721](https://github.com/kazuk/sql-fun/issues/1721).

sql-fun can convert and render PostgreSQL `ALTER FUNCTION` statements with
volatility (`VOLATILE`, `STABLE`, or `IMMUTABLE`) and parallel safety
(`PARALLEL SAFE`, `PARALLEL RESTRICTED`, or `PARALLEL UNSAFE`). A statement
can set either attribute or both, in either order. Other action types
combined with these attributes stop analysis during SQL conversion.

Schema and extension analysis records the requested attributes on the selected
function. An explicit signature matches exact input argument types, including
`INOUT` and `VARIADIC` arguments. Argument names and `OUT`-only arguments do
not participate in matching. Empty parentheses select a zero-input function.
Without a signature, the function name must identify a single visible candidate.
An unqualified name uses the search path, where an earlier schema hides a
later candidate with the same input signature. A schema-qualified name
restricts lookup to that schema. Ordinary and window functions can be altered.

Missing and ambiguous targets report
[`ownership_target_not_found`](../../diagnostics/ownership_target_not_found.md)
and [`ownership_target_ambiguous`](../../diagnostics/ownership_target_ambiguous.md).
An unknown input type reports
[`ownership_argument_type_not_found`](../../diagnostics/ownership_argument_type_not_found.md).
An explicitly matched procedure or a selected aggregate reports
[`ownership_invalid_target_kind`](../../diagnostics/ownership_invalid_target_kind.md).
Specifying the same attribute more than once reports
[`alter_function_duplicate_attribute`](../../diagnostics/alter_function_duplicate_attribute.md).
Analysis continues after a rejected change using the existing definition.

`ALTER FUNCTION f SET SCHEMA target_schema;` uses the same function
signature rules. The destination schema must exist. Later statements can
call the selected overload in its new schema. Other overloads stay in
their original schemas. A routine with the same name and input signature
in the destination reports
[`conflicting_creation`](../../diagnostics/conflicting_creation.md).
A missing destination schema reports
[`ownership_target_not_found`](../../diagnostics/ownership_target_not_found.md).
A rejected move leaves the catalog unchanged. Selecting the function's
current schema succeeds without changing its definition.

## ALTER PROCEDURE

Use the procedure's schema and input argument types to select one overload.
When every argument mode is omitted, PostgreSQL also considers the full
parameter list including output arguments. Specify modes to disambiguate
competing matches. Omitting the list requires a unique visible procedure. Empty
parentheses select a procedure with no input arguments. A function with the
same name cannot be altered as a procedure.

```sql
ALTER PROCEDURE public.refresh(integer)
  SECURITY DEFINER SET work_mem FROM CURRENT;
ALTER PROCEDURE public.refresh(integer) RENAME TO refresh_one;
ALTER PROCEDURE public.refresh_one(integer) SET SCHEMA maintenance;
```

Later statements see the new name and schema. The owner and settings follow
the selected overload. `OWNER TO` uses the usual ownership checks.
`DEPENDS ON EXTENSION` makes the procedure drop automatically with that
extension. `NO DEPENDS ON EXTENSION` removes that dependency. Neither action
changes membership in the extension.

Analysis applies `SET`, `RESET`, and `RESET ALL` in order. `SET ... TO DEFAULT`
clears the procedure's override. `SET ... FROM CURRENT` records an unknown
value because offline analysis cannot determine the runtime session setting.
It preserves other actions, including `SECURITY DEFINER` or `SECURITY INVOKER`.
A later explicit setting or reset supersedes the unknown value. PostgreSQL
checks server-specific parameter names and values at execution time.

A missing or ambiguous target, a conflicting destination signature, or
[repeated security clauses](../../diagnostics/alter_procedure_duplicate_attribute.md)
leaves the entire procedure unchanged. Analysis does not execute the procedure
or inspect its body.

## DROP PROCEDURE

Use the same [signature rules as ALTER PROCEDURE](#alter-procedure).
For example, if both `p(IN integer, OUT text)` and `p(integer, text)` exist,
`p(integer, text)` is ambiguous. Explicit modes distinguish them.

```sql
DROP PROCEDURE public.p(IN integer, OUT text) RESTRICT;
DROP PROCEDURE IF EXISTS public.p(IN integer, IN text), public.refresh();
```

Analysis resolves the entire list before removing any procedure. Repeating
a target removes it once. `IF EXISTS` skips missing procedures and unknown
argument types. An ambiguous target or an explicit signature that identifies
a function still rejects the entire statement.

The default `RESTRICT` blocks removal when recorded dependents require
`CASCADE`. Even with `CASCADE`, an extension can
[prevent removal](../../diagnostics/drop_procedure_dependency.md) of a member.
A procedure declared with `DEPENDS ON EXTENSION` can be dropped independently
unless it is also a member. Dropping it leaves the extension and argument
types available. Analysis does not infer dependencies from procedure bodies.
