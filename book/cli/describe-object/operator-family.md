# Operator family

Copy the entire PostgreSQL family ID, including the access method. Two
methods can have families with the same qualified name.

```sh
sql-fun list-object --schema-level builtin --kind operator-family
sql-fun describe-object --schema-level builtin 'operator-family:pg_catalog.integer_ops:btree'
```

The attributes give the qualified name and access method. Children include
strategy operators and support functions across all classes in the family,
including members added directly to the family. Each entry gives the member
name, slot number and left and right slot types. Ordering operators also
identify their ordering family. An empty list means the family has no members.

Unresolved slots make children partial or unavailable if none can be
shown. Creation and alteration locations are unavailable. Dependencies
and dependents can be incomplete. SQLite has no operator families.

The `name` components and `access_method` identify the object.
Each child gives its `kind` (Operator or Function), strategy or support
`number`, slot type references `left` and `right`, member `name` components
and optional `order_family` ID for ordering operators.

See the [shared response](../describe-object.md#reading-a-description) for
`OperatorFamily` metadata states, source ranges and both relationship lists.
