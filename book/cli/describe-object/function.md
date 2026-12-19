# Function

List the overloads and copy the complete `func:` ID for the one you want.
For example, given `public.overloaded(int4[])` returning `int4[]`, run

```sh
sql-fun list-object --kind function --name-prefix overloaded
sql-fun describe-object 'func:public.overloaded:1:I!pg_catalog.int4[]:pg_catalog.int4[]'
```

Read the parameters in child order, including OUT and TABLE columns.
For an anonymous row result, inspect the output parameters for its fields.

Each child has an optional `name`, a `mode` (In, Out, InOut, Variadic
or Table), a nullable type reference `data_type` and a `has_default`
flag. The default expression itself is unavailable.

Partial attributes give the overload's `qualified_name`, recorded role
`owner` and ordered `privilege_declarations`. The implementation
language is in `language` when known.

When known, `return_type` is a type reference and `parallel_safety` is
Safe, Restricted or Unsafe.
The flags `is_strict`, `returns_not_null` and `returns_set` indicate
null-input propagation, a non-null result guarantee and multiple results.
The optional `volatility` is Immutable, Stable or Volatile. When available,
`result_columns` lists each output's nullable `name` and `data_type`.

A false flag does not establish an explicit SQL declaration.
Creation requires a recorded source range, which builtins may lack.
ALTER history is partial when parallel safety changes have locations
and unavailable otherwise. Dependencies and dependents cover only
recorded direct relationships.

See the [shared response](../describe-object.md#reading-a-description) for
`Function` metadata states, source ranges and both relationship lists.
