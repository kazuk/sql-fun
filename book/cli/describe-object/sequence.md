# Sequence

```sh
sql-fun describe-object 'sequence:public.items_id_seq'
```

For a `sequence:` resource ID, the attributes include temporary status,
retained role ownership, and recorded privilege declarations. Attributes are
marked `partial` because the catalog does not retain the sequence's value type
and options. The description has no child definitions.

An `OWNED BY` association can appear as a partial dependency on the owning
table or view. The owning column is unavailable. CREATE and ALTER locations
and dependent objects are reported as `not_retained`. Progress is tracked in
[#545](https://github.com/kazuk/sql-fun/issues/545),
[#1451](https://github.com/kazuk/sql-fun/issues/1451), and
[#1452](https://github.com/kazuk/sql-fun/issues/1452).

Read `temporary` for temporary scope, `owner` for the optional role and
`privilege_declarations` for recorded grants and revocations.

See the [shared response](../describe-object.md#reading-a-description) for
`Sequence` metadata states, source ranges and both relationship lists.
