# View

```sh
sql-fun describe-object 'view:public.item%2Esummary'
```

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

Dependencies include registered uses in column defaults. Dependents
identify registered users of the view. Both lists can be partial. See
[operator relationships](https://github.com/kazuk/sql-fun/issues/1445).

Schema browsing currently initializes PostgreSQL schema contexts. SQLite
schema context initialization is tracked in [#1448][sqlite-initialization].

[sqlite-initialization]: https://github.com/kazuk/sql-fun/issues/1448

Each entry in `options` has a `name`, optional `namespace` and optional
JSON `value`. The `check_option` is `none`, `local` or `cascaded`.
Read `owner`, `rules`, `triggers` and `privilege_declarations` for the
role, attached objects and permission history. In `columns`, `name`,
`sql_type` (a type reference) and `expression` can be null. A missing
`default` key means no separate default expression was returned.

See the [shared response](../describe-object.md#reading-a-description) for
`View` metadata states, source ranges and both relationship lists.

After a rename or schema move, use the current resource ID from
`list-object`. A renamed output column carries its separate default.
The options reflect applied SET and RESET statements. Use the CREATE and
ALTER locations to trace changes across schema files.
