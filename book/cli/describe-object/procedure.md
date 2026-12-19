# Procedure

Run `sql-fun list-object --kind procedure` and copy the full ID of the
overload you want. For example, for a procedure declared as `public.invoke()`:

```sh
sql-fun describe-object 'proc:public.invoke:0:!'
```

Read `definition.children.value` in declaration order for parameter names,
modes, types and default presence. The language, owner and privilege
declarations appear in `definition.attributes.value` when retained.
Use `list-object --kind language` to match a language dependency in the
selected layer. Languages do not yet have their own description provider.

Each child has an optional `name`, a `mode` (In, Out, InOut, Variadic
or Table), a nullable type reference `data_type` and a `has_default`
flag. The default expression itself is unavailable.

Partial attributes give the overload's `qualified_name`, recorded role
`owner` and ordered `privilege_declarations`. The implementation
language is in `language` when known.

Creation is available only with a recorded source range. ALTER history
is not retained. Both relationship lists cover direct registrations only.

See the [shared response](../describe-object.md#reading-a-description) for
`Procedure` metadata states, source ranges and both relationship lists.
