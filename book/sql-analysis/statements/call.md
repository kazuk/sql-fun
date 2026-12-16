# CALL

Use PostgreSQL `CALL` to invoke a procedure declared with
[CREATE PROCEDURE](create-function.md). A qualified name restricts lookup
to that schema. For an unqualified name, sql-fun checks visible overloads
along the routine search path. An earlier schema hides the same signature
in a later schema. Argument types and implicit conversions determine which
visible overload matches.

```sql
CREATE PROCEDURE public.increment(IN x integer, OUT result integer)
LANGUAGE sql AS 'SELECT x + 1';

CALL public.increment(10, NULL);
CALL public.increment(result => NULL, x => 10);
```

Supply a position for each required parameter, including `OUT`. Use `NULL`
for an output-only argument. An `INOUT` argument supplies an input value.
You can omit parameters with defaults. Positional arguments must precede
named arguments. For a variadic parameter, pass individual values or use
`VARIADIC` with an array.

A function cannot be the target of `CALL`, and a procedure cannot be used
as an expression. Check [procedure_call_failed](../../diagnostics/procedure_call_failed.md)
when the target cannot be selected.

Analysis checks the invocation only. It does not execute the procedure,
apply body effects to the catalog, or report runtime output values.
