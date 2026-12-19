# Access method

For PostgreSQL, copy the ID from `sql-fun list-object --kind access-method`
and pass it unchanged to `sql-fun describe-object 'access-method:My%2EAm'`.
Here the database-wide name is `"My.Am"`. The dot belongs to the name.
Use `sql-fun list-object --schema-level default --kind access-method` to
find methods declared in the PostgreSQL installation’s `schema.sql`.

Read `definition.attributes.value.kind` for `table` or `index` and
`definition.attributes.value.handler` for the declared handler name.
For example, `public."a.b"` appears as `["public", "a.b"]`. These components
do not identify a specific function overload, so the handler may have no
corresponding dependency reference. Creation and alteration locations are
not retained. Access methods have no child definitions.
Check dependents for registered users of the method. Both relationship
lists can be incomplete.

See the [shared response](../describe-object.md#reading-a-description) for
`AccessMethod` metadata states, source ranges and both relationship lists.
