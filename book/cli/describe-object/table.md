# Table

```sh
sql-fun describe-object 'table:public.order%2Eitems'
```

## Attributes

The flags `temporary`, `partitioned` and `partition` identify temporary
scope, a partitioned parent and membership as a partition independently.
Check `row_security_enabled` for row security and `row_security_forced`
for enforcement on the owner. The optional `owner` is a role or session
keyword. Under `storage`, `clustered_on` names the clustering index when
recorded. The `replica_identity.mode` is `default`, `full`, `nothing` or
`using_index`. Only the last carries `resource_id`, nullable if the
index identity is unavailable.

## Children

Read `columns` in order. Each named column has a `name`, nullable type
reference `sql_type`, nullable `not_null` flag, inline `constraints` and
a `declaration` with these details.

- `default_expression` holds a structured default when recorded.
  For identity columns `identity_always` distinguishes ALWAYS (true)
  from BY DEFAULT (false). Otherwise it is null.
- `generated`, when set, contains the generation `expression` and
  `stored` (true for stored, false for virtual, null for unspecified).
- `collation` gives the resolved or requested name when available.
  Under `statistics`, look for the optional statistics `target` and
  distinct-count overrides `distinct` and `inherited_distinct` for
  the column alone and with inheritance.

The table-level `constraints` list covers named constraints. Both lists
give a nullable `name` and a tagged `kind` object. Read `kind.kind` to
interpret `kind.definition`.

- `check` gives the structured `expression`, `no_inherit` flag and
  nullable enforcement and validation flags `enforced` and `validated`.
- `null` and `not_null` give the affected `column`, `no_inherit` and
  `validated`.
- `primary_key` and `unique` list key `columns`, optional timing flags
  `deferrable` and `initially_deferred`, temporal `period_column` and
  `owned_index` ID when available. Table-level keys leave
  `initially_deferred` null even when deferrability is known.
- `exclusion` pairs each entry in `keys` with the operator reference at the
  same position in `operators`. It reports `access_method`, `deferrable`,
  `initially_deferred`, the explicit `tablespace` if supplied and the
  `owned_index` ID. Follow that ID for the predicate and included columns.
- `foreign_key` lists `source_columns`, the target ID `target_table`,
  `target_columns`, `supporting_index` ID and a `temporal_key` constraint
  reference where known. A null target list supplies no column names.
  In `actions`, `delete` and `update` hold the recorded action
  (no_action, restrict, cascade, set_null or set_default).
  `delete_columns` lists the affected subset when specified.
  In `options`, check `match_type` (simple, full or partial),
  `deferrable`, `initially_deferred` and `validated` where recorded.

Read `privileges` for the table and `row_type_privileges` for its row
type. The `links` object groups related IDs by `indexes`,
`serial_sequences`, `triggers` and `rules`.

Use `links.inheritance_parents` for direct parent resource IDs in declaration
order and `links.inheritance_children` for direct child IDs. Both use
`table:` IDs, including for foreign tables. Empty lists indicate no direct
links. Partition attachments are separate. A foreign table returns partial
children information including columns and inheritance links.

Use `links.partition_parent` for the direct parent table ID or null and
`links.partition_children` for the direct partition IDs. A partitioned
partition can have both a parent and children. For a foreign partition,
use the same `table:` ID and read `links.partition_parent` in the partial
children metadata. Detaching it clears the link on both tables.

While a partition is attached, its columns and constraints reflect inherited
NOT NULL and CHECK constraints. CHECK expressions refer to the partition's
own columns. Detaching preserves these constraints locally.

For a typed table, `links.of_type` is a type reference. Use its
`resource_id` to inspect the composite type. A new `OF` replaces that
reference and `NOT OF` returns it to null.

## History and relationships

Creation requires a retained source range. Applied ALTER locations
are in order. Missing ranges make the history partial or unavailable
if none survive. Dependencies cover retained table targets and dependents
include registered uses of table child identities. Both lists are partial
when populated and otherwise unavailable.

See the [shared response](../describe-object.md#reading-a-description) for
`Table` metadata states, source ranges and both relationship lists.
