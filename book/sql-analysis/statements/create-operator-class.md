# CREATE OPERATOR CLASS

sql-fun analyzes PostgreSQL operator-class declarations in schema and extension
scripts. The `USING` name must identify an existing index access method. Builtin
methods and methods declared earlier in the script are available. The input
type and referenced operators must exist before the declaration. The catalog
records a dependency on each user-defined input or storage type. An array type
dependency points to the generated array type.

An explicit `FAMILY` names an existing family for the same access method. When
`FAMILY` is omitted, the class uses a family with the same name and schema,
creating the family if needed. A `DEFAULT` class must be unique for its input
type and access method. A rejected declaration leaves the existing family and
classes unchanged.

Later [INSERT](insert.md) statements can resolve explicit conflict-target
operator classes. [CREATE INDEX](create-index.md) has its own analysis limits.
sql-fun records the support routine name. It uses explicitly supplied
associated types, the routine argument types written in SQL, or the class
input type according to the support slot. When a B-tree or Hash slot derives
its types from a routine signature and the signature is unavailable, specify
the associated types explicitly. PostgreSQL checks the named routine and its
native calling contract.

## Parser limitation

PostgreSQL 17 accepts the legacy `RECHECK` clause on an operator entry in
`CREATE OPERATOR CLASS` and ignores it. PostgreSQL 18 rejects the clause as a
syntax error. sql-fun uses a PostgreSQL 18-based parser even when you select the
PostgreSQL 17 catalog, so parsing fails before SQL analysis begins.

To analyze a legacy dump, remove the `RECHECK` clause from the affected
operator-class declarations. This preserves their meaning in PostgreSQL 17.
[Issue #1221](https://github.com/kazuk/sql-fun/issues/1221) records this limitation.

## Direct removal

PostgreSQL permits `DROP OPERATOR CLASS`. sql-fun cannot analyze this
statement or reflect its effects on dependent indexes
([#1707](https://github.com/kazuk/sql-fun/issues/1707)).
