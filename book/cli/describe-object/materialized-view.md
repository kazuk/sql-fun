# Materialized view

Use `sql-fun list-object --kind materialized-view` to find the ID. For
example, to inspect the PostgreSQL materialized view `public."item.summary"`,
run `sql-fun describe-object 'materialized-view:public.item%2Esummary'`.

Read `definition.children.value.columns` in output order. Each column includes
its effective name, resolved type and defining expression where available.
The retained query is in `definition.children.value.query`, using the same
structure as [ordinary views](view.md).

An explicit `USING` clause or `SET ACCESS METHOD` supplies an
`access_method.resource_id`.
Without an explicit method,
`access_method` is null. The description cannot tell you whether the view is
currently populated or when it was last refreshed.

Use the CREATE and ALTER locations to find the defining statements. Check the
status of dependencies and dependents before relying on the lists. A
`partial` list shows only the relationships retained by schema analysis.

Read `if_not_exists` for the creation guard, `owner` for the role and
`privilege_declarations` for permissions. The `replica_identity` follows
the [table storage format](table.md). Its `mode` is `default`, `full`,
`nothing` or `using_index`. Only the last carries a nullable index
`resource_id`. As with [view columns](view.md), `name`, `sql_type` and
`expression` can be null. A missing separate default omits `default`.

See the [shared response](../describe-object.md#reading-a-description) for
`MaterializedView` metadata states, source ranges and both relationship lists.
