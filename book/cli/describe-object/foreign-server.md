# Foreign server

For a PostgreSQL server named `"My.Server"`, copy the ID from
`sql-fun list-object --kind foreign-server` and run
`sql-fun describe-object 'foreign-server:My%2EServer'`. Server names are
database-wide. A dot inside the name stays encoded in the ID.

When the referenced wrapper is visible in the selected context,
`definition.attributes.status` is `partial` and
`definition.attributes.value.wrapper` gives its current name. When the wrapper
is unavailable in that context, the status is `not_retained` and no value is
returned. The catalog does not retain server OPTIONS, TYPE, VERSION,
or CREATE and ALTER locations. Omitted options do not imply that the server
was declared without options. Servers have no child definitions. Direct
dependencies can link to the wrapper. User mappings are not reported as
dependent objects.

See the [shared response](../describe-object.md#reading-a-description) for
`ForeignServer` metadata states, source ranges and both relationship lists.
