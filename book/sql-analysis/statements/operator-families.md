# CREATE, ALTER and DROP OPERATOR FAMILY

`CREATE OPERATOR FAMILY` declares a PostgreSQL operator family for an existing
index access method. Families can share a schema and name if their methods
differ. A later [CREATE OPERATOR CLASS](create-operator-class.md) can reference
the family by a qualified name or through the search path.

`sql-fun test` can check standalone `CREATE OPERATOR FAMILY` declarations
against the selected PostgreSQL catalog.

`ALTER OPERATOR FAMILY … ADD` and `… DROP` update independently added operator
and support-function memberships. A drop specifies the strategy or support
number and its associated type pair. PostgreSQL can bind members to a class or
require them for the family. Those members and builtin members cannot be removed
this way. Dropping an independent membership leaves the operator or routine
itself available. If any requested change fails, the entire statement leaves
the family unchanged.

PostgreSQL accepts standalone `DROP OPERATOR FAMILY name USING method`.
Schema initialization in sql-fun fails on this statement
([#1697](https://github.com/kazuk/sql-fun/issues/1697)).

An operator family can be added to or detached from an extension with
`ALTER EXTENSION … ADD/DROP OPERATOR FAMILY … USING …`. When a
[DROP TABLE cascade](drop-table.md) removes the extension, its operator
families are removed and their names are available for reuse with the same
access method.

Schema analysis treats each `FOR ORDER BY` reference to a sort family as an
automatic dependency. Removing the sort family removes the ordering
registration. That reference alone leaves the containing operator family,
any declaring operator class, and the operator itself available. This matches
the behavior observed for GiST and SP-GiST on PostgreSQL 17–19.

For custom index access methods, PostgreSQL's
[native handler callbacks](https://www.postgresql.org/docs/18/index-functions.html)
can adjust operator family member dependencies. SQL declarations alone cannot
reveal those adjustments, so sql-fun assumes the same automatic dependency.
The [PostgreSQL source](https://github.com/postgres/postgres/blob/REL_18_STABLE/src/backend/commands/opclasscmds.c#L1524-L1570)
shows that a member can instead require the sort family. In that case,
PostgreSQL may block a drop under `RESTRICT` or remove additional dependent
objects under `CASCADE` where sql-fun removes only the ordering registration.

A standalone `CREATE OPERATOR FAMILY` declaration in commands that render
SQL reports `query_deparse`. Schema files can still declare the family.
Rendering is tracked in [#1561](https://github.com/kazuk/sql-fun/issues/1561).

For `ADD FUNCTION`, sql-fun records the routine name. Supply associated
types explicitly when they cannot be derived from the SQL signature.
PostgreSQL checks the named routine and its native calling contract.

See PostgreSQL's [ALTER OPERATOR FAMILY documentation](https://www.postgresql.org/docs/18/sql-alteropfamily.html)
for additional forms.

## DROP OPERATOR FAMILY

```sql
DROP OPERATOR FAMILY IF EXISTS public.project_family USING btree RESTRICT;
```

The access method is required. An unqualified name uses the search path.
Families with the same name under another method or in another schema remain
available. `IF EXISTS` skips a missing family. An unknown method still causes
an error.

PostgreSQL system-required families cannot be removed, even by a cascading
drop. User-defined families included through `--definition-schema` follow the
same drop rules as families declared in the schema dump.

Dropping the family also removes its operator classes and memberships. The
operators and support functions remain available. With `RESTRICT` (the
default), a registered dependency such as an index that needs one of those
classes blocks the entire drop. `CASCADE` also removes those dependents.

For example, if [CREATE INDEX](create-index.md) selects a class in the
family, dropping that family with `CASCADE` removes the index and leaves
its table in place. If a PRIMARY KEY or UNIQUE constraint has adopted
that index, CASCADE also removes the constraint. The same rules apply when
CREATE TABLE or ALTER TABLE creates the index implicitly. If any key uses
a default class in the family, RESTRICT blocks the drop and CASCADE removes
both the constraint and its index, leaving the table in place.

For [unnamed constraints](create-table.md), the backing index is absent
from the catalog ([#1375](https://github.com/kazuk/sql-fun/issues/1375)).
RESTRICT can miss this dependency and CASCADE can leave the constraint
in place.
