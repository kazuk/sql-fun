# Schema

Use `sql-fun list-object --kind schema` to find a PostgreSQL schema, including
an empty one. For example, if the list shows `schema:My%2ESchema` for
`"My.Schema"`, run `sql-fun describe-object 'schema:My%2ESchema'`.

Read `definition.attributes.value` for the current `name`, recorded owner and
`comment`, ordered privilege declarations and extension membership. An omitted
owner in the SQL can leave `owner` null. The command does not guess the role
that ran the statement.

Schema descriptions have no child definitions. Use
`sql-fun list-object --schema 'My.Schema'` to browse current objects. Schema
creation and alteration locations and dependents are unavailable. Dependencies
are partial when an extension membership is recorded and otherwise unavailable.

The schema's `owner` uses the role format, `privileges` lists declarations,
and `extension` names the containing extension when recorded.

See the [shared response](../describe-object.md#reading-a-description) for
`Schema` metadata states, source ranges and both relationship lists.
