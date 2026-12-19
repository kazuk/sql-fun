# Aggregate

```sh
sql-fun describe-object 'aggregate:public.total:1:I!pg_catalog.int4:pg_catalog.int4'
```

Run `sql-fun list-object --kind aggregate` and copy the complete
`aggregate:` ID into `sql-fun describe-object`. Keep the argument and
result types in the ID to select the same overload.

Read the arguments in child order. Attributes show the result type and
recorded parallel safety, owner and privilege declarations. For a schema
aggregate, inspect `support.value` for the state type, transition function,
optional final and combine functions, and sort operator. You can pass each
function ID to `describe-object`. The sort operator is a name only.

A null final function in a present support record means no final function
was recorded. For builtins, `support.status` can be `not_retained`, so you
cannot tell which functions were used. Attributes are partial because the
initial condition is unavailable. Source locations, ALTER history and direct
relationships have the same coverage limits as [functions](function.md).

Each child has an optional `name`, a `mode` (In, Out, InOut, Variadic
or Table), a nullable type reference `data_type` and a `has_default`
flag. The default expression itself is unavailable.

Partial attributes give the overload's `qualified_name`, recorded role
`owner` and ordered `privilege_declarations`.

When known, `return_type` is a type reference and `parallel_safety` is
Safe, Restricted or Unsafe. ALTER history is partial when parallel changes
have locations and unavailable otherwise.

Within support, `state_type` describes the accumulator. The function IDs
are `transition`, `final_function` and `combine`.
In a partial support record, a null ID can mean that the recorded
function overload could no longer be resolved.
Use `sort_operator` for the optional operator name.

See the [shared response](../describe-object.md#reading-a-description) for
`Aggregate` metadata states, source ranges and both relationship lists.
