# Trigger

For a cloned row trigger, `partition_parent` in the attributes references
the trigger on the direct parent table. Other triggers have a null parent.
Detaching the partition removes the clone.

Copy the complete ID from `sql-fun list-object --kind trigger`. PostgreSQL
allows the same trigger name on different relations, so the ID includes
the owning table or view. For example, a trigger named `"log:id"` on
`public.entries` can be inspected with
`sql-fun describe-object 'trigger:public.entries:public.log%3Aid'`.
SQLite triggers are schema-scoped. Their IDs use `!` in the parent position.

The attributes show the trigger and target names as arrays of identifier
components, firing time, row or statement granularity, creation options and
whether a WHEN condition exists. PostgreSQL descriptions also include the
activation mode, function name and arguments, and applicable constraint
settings. ALTER locations are not retained.

The children list events and UPDATE OF columns in order. A SQLite column
that did not resolve has `resolved: false`. PostgreSQL transition aliases
identify old or new rows. SQLite bodies list command kinds in execution
order. These summaries omit the SQL text of conditions and commands.

Read `name` and optional `target` as component arrays. The `timing`
is before, after or instead_of. The `granularity` is row or statement.
The optional `activation` is ordinary, disabled, replica or always.
Check `has_predicate` for WHEN and `flags.replaces`, `flags.if_not_exists`
and `flags.temporary` for the creation clauses. When present, `function`
gives `name` components and string `arguments`. A `constraint` records
optional referenced `relation` components, `deferrable` and the initial
timing flag `initially_deferred`.

Each entry in `events` has a `kind` (insert, delete, update or truncate)
and `columns` with `name` and `resolved`. Entries in `transitions` give
the alias `name`, `is_new` flag and optional `relation` components.
The nullable `commands` list summarizes insert, update, delete or select.
A function body leaves `commands` null. An unknown command or missing
transition relation makes children partial. Creation needs a retained
source range. Direct dependencies and dependents can be incomplete.

Attributes are partial if the target or a specified FROM relation
cannot be recovered.

See the [shared response](../describe-object.md#reading-a-description) for
`Trigger` metadata states, source ranges and both relationship lists.
