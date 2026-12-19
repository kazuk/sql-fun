# Extension

```sh
sql-fun describe-object 'extension:My%2EExt'
```

Use `sql-fun list-object --kind extension` to find an ID such as
`extension:My%2EExt` for PostgreSQL extension `"My.Ext"`. Extension names
are database-wide. Pass the ID unchanged, without adding a schema.

In `definition.attributes.value`, `schema` gives the effective installation
schema when known. A retained `declaration` shows the explicit `SCHEMA`
option and whether the statement used `IF NOT EXISTS`. An extension loaded
from a script can have a null `declaration`. Attributes are partial because
version and role ownership are unavailable.

Look for members in the direct relationship lists. A member can appear in
both lists when the catalog records membership and the reverse ownership
relationship. These lists can be incomplete. Creation and alteration
locations are unavailable.

The nested `declaration.schema` can be null even when the effective
schema is known. Check `declaration.if_not_exists` for the guard.
Extensions have no child definitions.

See the [shared response](../describe-object.md#reading-a-description) for
`Extension` metadata states, source ranges and both relationship lists.
