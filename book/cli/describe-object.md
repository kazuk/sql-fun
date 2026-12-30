# describe-object

Copy the resource ID from [list-object](list-object.md) and pass it unchanged.

```sh
sql-fun describe-object 'table:public.order%2Eitems'
```

The command uses the configured project datasource and schema dump.
Use the same datasource and schema options that you used to list the object.
The command prints one JSON object. Select the same `--schema-level`
for both commands. Each successive level adds to the preceding one.

- `builtin` loads extracted catalog definitions.
- `default` adds the server's default SQL.
- `extensions` adds configured extensions.
- `project` (the default selection) adds the project dump.

Keep percent escapes, overload signatures and parent IDs intact.
For example, `%2E` above represents a dot within the table name.

Lookup uses the effective catalog for the selected context. Inherited objects
are accessible while visible. A local replacement takes precedence. A drop or
rename can hide the prior identity.

## Reading a description

The returned `resource_id` identifies the object. Use `definition.kind`
to select a [kind reference](#object-kinds). It describes the contents of
`definition.attributes.value` and `definition.children.value`.

Check each metadata object's `status` before reading `value`.

- `present` carries the retained value, including a known empty list.
- `partial` carries only the recorded subset.
- `absent` means known absence and has no value key.
- `not_retained` means unavailable and has no value key.

Inside a value, JSON null can mean an omitted option or unavailable
detail. A false flag is distinct from null. A present definition section
covers its exposed fields and need not reproduce the original SQL.

The `creation` location and each entry in `alterations` use the recorded
file `path` and zero-based UTF-8 byte offsets `start` (inclusive) and
`end` (exclusive). An empty present ALTER list records zero changes.

Follow `dependencies` to what the object uses and `dependents` to what
uses it. These are direct links. In either direction, a retained subset
is `partial` and missing registrations can yield `not_retained`.
Only references with `kind` equal to `object` have a standalone
`resource_id`. For `column` or `constraint`, inspect `name` within
`owner_resource_id`. For `inline_foreign_key`, use the declaration
`slot` within that owner.

### Types and permissions

A type reference gives a readable `display` and, when available, an exact
`resource_id`, array flag `array`, ordered declaration arguments
`modifiers` and encoded type modifier `encoded_modifier`. For an array, the ID can
refer to the element type. Check `array` before interpreting the ID.
Null modifiers mean no declaration arguments were retained. An empty
array of modifiers records a declaration without arguments.

Privilege declarations describe recorded statements. Effective access
also depends on role membership. Each `operation.kind` is `grant` with
boolean `options` for the grant option, or `revoke` with options
`grant_option_only` and `cascade`. Each entry in `privileges` gives a
privilege `name` and any scoped `columns`. Read `grantees` for recipients
and optional `grantor` for the granting role. Role `kind` is `public`,
`named` or `session`. The latter two carry a `name`.

## Object kinds

Some listed kinds lack a description provider. See
[API errors](../api/server-api.md#inspection-errors).

- [Tablespace](describe-object/tablespace.md)
- [AccessMethod](describe-object/access-method.md)
- [Aggregate](describe-object/aggregate.md)
- [Cast](describe-object/cast.md)
- [Collation, conversion, text search parser and configuration](describe-object/schema-members.md)
- [Extension](describe-object/extension.md)
- [ForeignDataWrapper](describe-object/foreign-data-wrapper.md)
- [ForeignServer](describe-object/foreign-server.md)
- [Function](describe-object/function.md)
- [Index](describe-object/index.md)
- [MaterializedView](describe-object/materialized-view.md)
- [OperatorClass](describe-object/operator-class.md)
- [OperatorFamily](describe-object/operator-family.md)
- [Operator](describe-object/operator.md)
- [Procedure](describe-object/procedure.md)
- [Rule](describe-object/rule.md)
- [Schema](describe-object/schema.md)
- [Sequence](describe-object/sequence.md)
- [Table](describe-object/table.md)
- [TextSearchDictionary](describe-object/text-search-dictionary.md)
- [TextSearchTemplate](describe-object/text-search-template.md)
- [Trigger](describe-object/trigger.md)
- [Type](describe-object/type.md)
- [View](describe-object/view.md)
