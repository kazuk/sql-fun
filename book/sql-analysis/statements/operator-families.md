# CREATE OPERATOR FAMILY and ALTER OPERATOR FAMILY

`CREATE OPERATOR FAMILY` declares a PostgreSQL operator family for an existing
index access method. Families can share a schema and name if their methods
differ. A later [CREATE OPERATOR CLASS](create-operator-class.md) can reference
the family by a qualified name or through the search path.

`ALTER OPERATOR FAMILY … ADD` and `… DROP` update independently added operator
and support-function memberships. A drop specifies the strategy or support
number and its associated type pair. PostgreSQL can bind members to a class or
require them for the family. Those members and builtin members cannot be removed
this way. Dropping an independent membership leaves the operator or routine
itself available. If any requested change fails, the entire statement leaves
the family unchanged.

An operator family can be added to or detached from an extension with
`ALTER EXTENSION … ADD/DROP OPERATOR FAMILY … USING …`. When a
[DROP TABLE cascade](drop-table.md) removes the extension, its operator
families are removed and their names are available for reuse with the same
access method.

A standalone `CREATE OPERATOR FAMILY` declaration in commands that render
SQL reports `query_deparse`. Schema files can still declare the family.
Rendering is tracked in [#1561](https://github.com/kazuk/sql-fun/issues/1561).

For `ADD FUNCTION`, sql-fun records the routine name. Supply associated
types explicitly when they cannot be derived from the SQL signature.
PostgreSQL checks the named routine and its native calling contract.

See PostgreSQL's [ALTER OPERATOR FAMILY documentation](https://www.postgresql.org/docs/18/sql-alteropfamily.html)
for additional forms.
