# describe-object

Copy the resource ID from [list-object](list-object.md) and pass it unchanged.

```sh
sql-fun describe-object 'table:public.order%2Eitems'
```

The command uses the configured project datasource and schema dump.
Use the same datasource and schema options that you used to list the object.
For builtin objects, you can select `--schema-level builtin`.

Lookup uses the effective catalog for the selected context. Inherited objects
are accessible while visible. A local replacement takes precedence. A drop or
rename can hide the prior identity.

The description includes recorded creation and ALTER locations, attributes,
child definitions, and direct dependencies and dependents. The output
distinguishes known absence, information the catalog did not retain, and
partially retained collections. An existing object whose kind does not yet
have a description provider produces an explicit error. Description providers
are tracked in [#1065](https://github.com/kazuk/sql-fun/issues/1065).

## Ordinary views

For a `view:` resource ID, the definition includes declared view options,
CHECK OPTION and owner where retained. The children include the effective
output columns in order, their resolved types and expressions where available,
and JSON representing the analyzed defining query. The query JSON follows the
retained analysis representation and has no stable expression schema.
The child definition is marked `partial` because nested output expressions
and some retained view properties are [not yet projected][view-projection].

[view-projection]: https://github.com/kazuk/sql-fun/issues/1447

For ordinary views, the description reports retained CREATE and applied ALTER
file paths and byte ranges. A view with no recorded alterations has an empty
ALTER list. If the catalog recorded only some locations for applied
alterations, the list is marked `partial`.

The catalog dependency lists can be partial. See
[operator relationships](https://github.com/kazuk/sql-fun/issues/1445).

Schema browsing currently initializes PostgreSQL schema contexts. SQLite
schema context initialization is tracked in [#1448][sqlite-initialization].

[sqlite-initialization]: https://github.com/kazuk/sql-fun/issues/1448

## Sequences

For a `sequence:` resource ID, the attributes include temporary status,
retained role ownership, and recorded privilege declarations. Attributes are
marked `partial` because the catalog does not retain the sequence's value type
and options. The description has no child definitions.

An `OWNED BY` association can appear as a partial dependency on the owning
table. The owning column is not currently retained. Source locations and
dependent objects are reported as `not_retained`. Progress is tracked in
[#545](https://github.com/kazuk/sql-fun/issues/545),
[#1451](https://github.com/kazuk/sql-fun/issues/1451), and
[#1452](https://github.com/kazuk/sql-fun/issues/1452).
