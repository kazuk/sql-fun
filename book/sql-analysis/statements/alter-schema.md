# ALTER SCHEMA

## PostgreSQL

After `ALTER SCHEMA ... RENAME TO`, use the new schema name to refer to
existing tables and views in later statements.

```sql
CREATE SCHEMA columnar;
CREATE TABLE columnar.items (id integer);
ALTER SCHEMA columnar RENAME TO columnar_internal;
SELECT id FROM columnar_internal.items;
```

Creating another schema named `columnar` starts an empty schema.
The table remains in `columnar_internal`.

Use the new qualified name in `DROP OPERATOR CLASS` after renaming its schema.
Existing indexes keep their operator-class dependencies, so `RESTRICT` still
blocks the drop while a dependent index exists.

Dependencies on collations, operators, operator classes and operator families
continue to refer to the original declarations after a rename. Creating a new
object under an old name does not transfer those dependencies. For example,
dropping a collation with `CASCADE` removes its dependent composite attributes
from the moved type, even if a new type uses the old name.
Operator commutator and negator relationships also follow their target
overloads. Use the new qualified name to
[complete a reserved operator](create-operator.md).

Text search configurations also follow the renamed schema. Use the new
qualified name as the source in `CREATE TEXT SEARCH CONFIGURATION ... (COPY = ...)`
and as the target in `ALTER EXTENSION ... ADD/DROP TEXT SEARCH CONFIGURATION`.
Existing extension membership follows the configuration through each rename.
An extension drop that removes the original configuration leaves a new
configuration created under the old name intact.

## Diagnostics

If the original schema is missing, analysis reports
[ownership_target_not_found](../../diagnostics/ownership_target_not_found.md).
If the new name is already in use, analysis reports
[conflicting_creation](../../diagnostics/conflicting_creation.md).
In either case, the catalog stays unchanged.

## Limitations

After a rename, listings of sequences and foreign tables can omit
objects or show their original names. See
[#1796](https://github.com/kazuk/sql-fun/issues/1796).

Dependency checks for routines can still use the original qualified name.
See [#1721](https://github.com/kazuk/sql-fun/issues/1721).
