# Rule

PostgreSQL rule names are local to a table or view. Copy the entire ID from
`sql-fun list-object --kind rule`, including the parent. For example, to inspect
the rule `"skip:insert"` on `public.items`, run
`sql-fun describe-object 'rule:public.items:skip%3Ainsert'`.

In `definition.attributes.value`, follow `parent.resource_id` to the current
table or view. Read `name`, `event` and the effective `activation` mode
(`ordinary`, `disabled`, `replica` or `always`). The flag `replaces` records
`OR REPLACE` in the definition. The flag `instead` indicates whether the rule
substitutes its actions for the original operation.

`has_predicate` indicates a WHERE condition. The `actions` array lists statement
kinds in order. For DO NOTHING the array is empty. If analysis could not retain
a statement kind, its position contains `unknown` and the attributes status is
`partial`. These summaries omit SQL text. Rule ALTER history is not retained.

Creation requires a recorded source range. Rules have no children.
Dependencies and dependents show only registered direct links. Events
and known actions are select, insert, update or delete.

Attributes are unavailable if the parent kind cannot be recovered.

See the [shared response](../describe-object.md#reading-a-description) for
`Rule` metadata states, source ranges and both relationship lists.
