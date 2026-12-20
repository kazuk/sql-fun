# Server API Reference

Use a persistent connection to browse a PostgreSQL schema, inspect one
object, [analyze SQL](check-analysis-design.md) and read paged results.
See the [method reference](methods.md) for schemas.
You can also [use the CLI bridge](cli-api.md).

## Browse and inspect a schema

After [authentication](initialize.md), call
`initialize_schema_context` with
the selected schema inputs. Review diagnostics and keep the returned
`context_handle` on that connection. See the
[initialization workflow](check-analysis-design.md) for file selection.

### List objects

Send `list_object` with the `context_handle` returned by
schema initialization on the same connection.
This searches the selected layer's definitions.
Catalog updates can copy inherited overloads into that layer. Such overloads
can appear in results, for example after a table rename affects a sibling
function overload.
Specify `object_kinds` to match any of those concrete kinds. Omit it or send
an empty array to match every supported kind. Use `name_prefix`,
`name_contains`, and `schema` for literal, case-sensitive filters. Every
supplied name or schema filter must match.
Use `Language` (CLI `--kind language`) to list procedural languages. Their
names are unqualified, so a schema filter excludes them. For example,
`plpgsql` has the resource ID `language:plpgsql`.

The result is a collection. Use its handle to call `read_collection` and release
it with `release_collection` when finished.
Each item has `qualified_name`, `display_hint`,
and `resource_id`. The latter is the exact identity in the selected context.
Keep the entire identifier, including its percent escapes, when storing it
or passing it between API operations. The display fields are intended for
human readers.

A resource ID starts with the concrete kind followed by a colon. A named
object uses its qualified name, for example `table:public.orders`. Literal
delimiters inside components use uppercase UTF-8 percent escapes, so a table
named `order.items` in `public` is `table:public.order%2Eitems`. Routine,
operator, and parent-scoped IDs carry additional identity fields. Clients can
use the returned string as-is, including for overloaded objects.

### Inspect one object

Send `describe_object` with the same
`context_handle` and exact `resource_id` in JSON-RPC `params`. Lookup
uses the effective catalog, including visible inherited objects. Local
definitions take precedence and drops or renames can hide an old ID.

The single result echoes `resource_id`. Read `definition.kind` to select
the [field reference](../cli/describe-object.md#object-kinds) for
`definition.attributes` and `definition.children`. Check `creation` and
`alterations` for source byte ranges, `dependencies` for direct targets
and `dependents` for direct users. Each category has a `status`.
Only `present` and `partial` carry a `value`. Distinguish known absence
(`absent`) from missing information (`not_retained`). See the
[shared response](../cli/describe-object.md#reading-a-description)
for child references and nullable fields.

For a table, read `definition.children.value.links` to identify its direct
inheritance parents and children and its associated composite type in this
context. The [table reference](../cli/describe-object/table.md) describes
the ordering and optional type reference. A dependency alone does not
identify which of these relationships exists.

## Inspection errors

Malformed IDs return JSON-RPC error `-32602`. A missing or masked resource
returns `-32054`, a known resource with a pending description provider returns
`-32031`, and an ambiguous catalog identity returns `-32011`. Context handles
use `InvalidContextHandle` when unknown on this connection.
