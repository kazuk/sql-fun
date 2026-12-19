# Schema

Use `sql-fun list-object --kind schema` to find a PostgreSQL schema, including
an empty one. For example, if the list shows `schema:My%2ESchema` for
`"My.Schema"`, run `sql-fun describe-object 'schema:My%2ESchema'`.

Read `definition.attributes.value` for the `name`, the original
`if_not_exists` flag, the recorded owner and `comment`, ordered
privilege declarations and extension membership.
An omitted owner in the SQL can leave `owner`
null. The command does not guess the role that ran the statement.

`definition.children.value` lists statements embedded in `CREATE SCHEMA`
in declaration order. If a statement has no resolved definition, its
position is marked `unknown` and the list status is `partial`. For example,
`CREATE TABLE IF NOT EXISTS` can skip an existing table. An empty list
can also mean that all objects were created separately.
Use `sql-fun list-object --schema 'My.Schema'` to
browse current objects. Schema creation and alteration locations and
dependents are unavailable. Dependencies are partial when an extension
membership is recorded and otherwise unavailable.

Each child has a `kind`. For `table`, `view`, `sequence` and `index`, the
`value` is an array of name components. A `trigger` value gives its `name`
and optional parent `relation` as component arrays. A `privileges` value
is one privilege declaration. An `unknown` entry has no value.
The schema's `owner` uses the role format, `privileges` lists declarations,
and `extension` names the containing extension when recorded.

See the [shared response](../describe-object.md#reading-a-description) for
`Schema` metadata states, source ranges and both relationship lists.
