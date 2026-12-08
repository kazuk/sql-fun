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

For a `view:` resource ID, attributes include declared view options, CHECK
OPTION, retained ownership, attached rule and trigger resource references, and
recorded GRANT and REVOKE declarations. Rule and trigger references use the
resource IDs returned by `list-object`. Privilege declarations describe the
recorded statements. Effective permissions can also depend on role membership
and other grants.

The children list effective output columns in order, with resolved types and
expressions where available. A column with a standalone view default has a
`default` expression. The SELECT expression remains in `expression`.

The defining `query` is JSON. A `Simple` node contains its own ordered
`result_columns` and SELECT clauses. A `Set` node has `left` and `right` query
operands. A `Query` node holds the CTEs, its `body`, and trailing clauses.
A `Values` node holds the value rows. For example, the first projection
of the right operand of a top-level UNION is under
`children.value.query.Query.body.Set.right.Query.body.Simple.result_columns[0].expression`
when the UNION is represented inside a query boundary. Subqueries in expressions
use the same query representation. The representation reflects the definition
retained after analysis. Expression variants may evolve as SQL support expands.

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
