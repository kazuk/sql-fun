# Foreign data wrapper

For a PostgreSQL wrapper named `"My.W"`, copy the ID from
`sql-fun list-object --kind foreign-data-wrapper` and run
`sql-fun describe-object 'foreign-data-wrapper:My%2EW'`. Wrapper names are
database-wide. The encoded dot belongs to the name.

In `definition.attributes.value`, named handlers and validators preserve the
identifier components as written.
Each `components` array keeps quoted names containing dots in a single entry.
A missing handler or validator has kind `absent`, whether the clause was
omitted or explicitly specified as `NO`. Options retain declaration order
and empty strings.

The catalog does not retain CREATE or ALTER locations for wrappers.
Direct references can include dependent foreign servers. Callback identifiers
are not reported as function references because they do not identify overloads.

Read `handler` and `validator` by `kind`. Only `named` carries `components`.
Each entry in `options` has an option `name` and string `value`.
Wrappers have no child definitions.

See the [shared response](../describe-object.md#reading-a-description) for
`ForeignDataWrapper` metadata states, source ranges and both relationship lists.
