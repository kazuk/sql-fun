# Cast

Use `sql-fun list-object --kind cast` to find a PostgreSQL cast. Direction
matters. For example, `sql-fun describe-object 'cast:public.A%2EB:public.dest'`
describes the conversion from `public."A.B"` to `public.dest`.

Read `definition.attributes.value.source` and `target` for the type references.
The `context` indicates whether conversion is explicit, allowed on assignment,
or implicit. `preferred_implicit` marks a preferred implicit conversion.

When `method.status` is `present`, inspect `method.value.kind`:

- `binary` uses the same binary representation.
- `in_out` uses the source output and target input functions.
- `builtin_function` includes the recorded `signature`.
- `schema_function` includes the qualified `name` and ordered `arguments`
  identifying the overload.

A `not_retained` method leaves the mechanism unknown. Casts have no children.
Creation and ALTER locations are unavailable. SQLite CAST expressions do
not define catalog objects.

The `no_conversion` context denotes no conversion. A missing method
makes attributes partial. In a schema function, the name is a component
array and a null argument leaves that type unknown. Both dependencies
and dependents report only retained direct links.

See the [shared response](../describe-object.md#reading-a-description) for
`Cast` metadata states, source ranges and both relationship lists.
