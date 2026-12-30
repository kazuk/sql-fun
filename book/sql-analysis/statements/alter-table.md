# ALTER TABLE

## Overview

Supported schema changes update the analysis catalog for later statements in
explicitly selected schema files; they do not execute database migrations. See
the [shared schema-definition policy](../statements.md).

Catalog changes and their source history are recorded together after
validation. A rejected statement leaves the previous schema visible to later
statements, including dependent objects. An alteration skipped by a supported
existence clause leaves the catalog and history unchanged.

### Moving a PostgreSQL table

After `ALTER TABLE public.items SET SCHEMA archive;`, use `archive.items`
in later statements. The schema must already exist. The name `public.items`
becomes available for a different table.

The table's indexes, constraints, row type, array type and owned sequences
move with it. A sequence used only in a column default stays in its original
schema. Inheritance children and partitions also stay in place. A name
conflict for any moving relation or type prevents the whole move.

Moving the same table a second time can leave owned sequences behind
([#1797](https://github.com/kazuk/sql-fun/issues/1797)).

### Inheritance and typed tables

PostgreSQL `INHERIT parent` requires the child to have compatible columns
and inheritable constraints already. The child can have additional columns.
A row-level trigger that uses transition tables prevents the child from
joining the hierarchy. A statement-level trigger can use transition tables.
Duplicate parents and inheritance cycles are rejected. `NO INHERIT parent`
removes a direct association and leaves the columns, constraints and other
parents in place. When the last parent supplying a column is detached,
the child keeps that column as a local declaration.

By default, a column added to a parent also appears in ordinary and foreign
descendants. An explicit `*` after the parent name has the same effect.

```sql
CREATE TABLE parent (id integer);
CREATE TABLE child (title text) INHERITS (parent);
ALTER TABLE parent * ADD COLUMN label text;
SELECT * FROM child; -- id, title, label
```

An existing compatible column merges with the new declaration. An incompatible
column in any descendant prevents the entire change. Dropping a column from a
parent preserves a child's own declaration and contributions from other
parents. `ALTER TABLE ONLY parent DROP COLUMN label` keeps the column in each
direct child as a local column. You cannot use `ONLY` to add or rename a
column on a parent with children.

A new column's `UNIQUE`, `PRIMARY KEY` and `REFERENCES` constraints apply
only to the parent. Children inherit the primary key column's `NOT NULL`
requirement.

Setting or dropping a default also replaces or clears a child's own default.
Use `ONLY` to leave child defaults unchanged. Inheritable `CHECK` constraints
propagate to children. A `NO INHERIT` check applies to the named table alone.

When two parents supply the same named `CHECK`, dropping it from one parent
with `ONLY` leaves the other parent's constraint in effect. If you then drop
it recursively from the second parent, PostgreSQL 15–17 keep a local copy
on the child. PostgreSQL 18 and later remove it unless the child also
declared it locally.

PostgreSQL 18 and later distinguish a child's own `NOT NULL` constraint from
an inherited one. Dropping the parent's constraint preserves the child's own
constraint. On earlier versions, a recursive drop also allows nulls in the
child column.

`ALTER TABLE ONLY parent ALTER COLUMN id SET NOT NULL` leaves existing
children unchanged. If the parent already has children, PostgreSQL 18 and
later also exclude this new constraint from future children.

`OF composite_type` associates a table with a composite type whose fields
match the table columns in order. A second `OF` can replace that type.
`NOT OF` removes the association from a typed table and retains its columns.
Inspect the [table links](../../cli/describe-object/table.md) to check the
current associations.

Both `INHERIT` and `OF` compare effective column collations. For example,
a `text` column with no explicit collation matches `text COLLATE
pg_catalog."default"` when that is the database default.

After `NOT OF`, the columns retain their type modifiers and collations even
if you drop the original composite type. For example, a column declared as
`varchar(4) COLLATE "C"` matches the same declaration in a new composite
type, but `OF` rejects `varchar(3) COLLATE "C"`.

### Column defaults

For ordinary PostgreSQL columns, `ALTER COLUMN SET DEFAULT` replaces the
default with a scalar expression assignable to the column type. For example,
an integer column accepts a numeric default but rejects a boolean one.
`ALTER COLUMN DROP DEFAULT` removes the default and succeeds even when none
is set. Replacing or removing a default releases its previous sequence
references unless the new expression also uses them.

Both actions require an existing column. Identity columns and generated
columns (stored or virtual) reject both actions and retain their definitions.

### Selecting a clustering index

PostgreSQL `CLUSTER ON` records the clustering index for the target table.
The index must exist in the table's schema and belong to that table. An
explicitly named key constraint also needs an available relation name for its
implicit index. An existing relation with that name causes the alteration to
be rejected.

`SET WITHOUT CLUSTER` clears the selection and leaves the index in place.
It also succeeds when no index is selected.

### PostgreSQL table storage

Later DDL and query analysis see the updated table metadata. For example,

```sql
ALTER TABLE items SET UNLOGGED, SET TABLESPACE archive;
ALTER TABLE items SET (fillfactor = 80, toast.autovacuum_enabled = false);
ALTER TABLE items RESET (fillfactor);
```

The table remains unlogged in `archive` with the TOAST setting intact.
`SET LOGGED` restores logging. `SET TABLESPACE` requires a tablespace in
the analysis catalog. See [tablespace placement](tablespaces.md#placement).
`SET WITHOUT OIDS` is
accepted for compatibility and leaves the columns unchanged.

`SET ACCESS METHOD` requires a known table access method, including those
declared with `CREATE ACCESS METHOD`. PostgreSQL 17 and later also accept
`SET ACCESS METHOD DEFAULT`, which clears the explicit choice without
assuming which method the server uses. Changing the method moves the
table between the methods’ dependent lists. Selecting `DEFAULT` removes
the explicit dependency.

After a change between two known, distinct methods, another
`SET ACCESS METHOD` in the same statement rejects the entire statement.
Repeating the current method first still permits a later change. When the
current or requested method depends on a server default, sql-fun cannot
determine whether that step changes the method.

`SET` adds or replaces each named parameter. `RESET` removes only matching
names in the specified namespace. sql-fun retains unknown parameters and
does not check storage compatibility, method-specific rules, value ranges
or interactions between parameters. PostgreSQL can reject these settings
when executing the statement.

### Adding columns

Ordinary `ADD [COLUMN]` appends columns to an existing table in the analysis
catalog. Subsequent queries see their declared types, order, defaults,
nullability and supported inline constraints. PostgreSQL serial declarations
also create the modeled sequence and dependency. Named and unnamed keys create
modeled indexes. Database-generated index names are not inferred.

```sql
CREATE TABLE measurements(low integer);
ALTER TABLE measurements
    ADD COLUMN high integer CHECK(low < high),
    ADD COLUMN label text;
SELECT low, high, label FROM measurements;
```

Inline CHECK can reference existing columns and other columns added by the
same statement, including later additions. CHECK stays associated with its
declaring column and retains its options and resolved references. It does not
imply NOT NULL. The [shared CHECK rules](create-table.md#check-constraints) apply.
Additions can be combined with supported column-attribute operations and
ADD CHECK/key/reference constraints. PostgreSQL operation phases determine
visibility: SET NOT NULL can target a newly added column, whereas DROP NOT NULL
runs before additions and requires a column that already exists.

PostgreSQL `IF EXISTS` skips an absent table. `ADD COLUMN IF NOT EXISTS` skips an
occupied name before resolving the requested definition, even if that definition
names an absent type. An occupied name without that clause is rejected. SQLite
uses case-insensitive column-name comparisons and does not accept those
PostgreSQL existence clauses. SQLite ADD COLUMN rejects PRIMARY KEY and UNIQUE.

A rejected supported operation leaves the entire statement unapplied, including
columns, constraints, implicit objects and applied source history. Later
statements can still be analyzed. Successful alterations retain their source
association. Previously analyzed PostgreSQL views keep their original output
columns after a base table gains columns.

This is static schema analysis: it does not inspect row contents, prove a new
NOT NULL/CHECK holds for stored rows, or evaluate arbitrary constant inputs.
SQLite restrictions whose outcome depends on table emptiness, existing rows or
foreign-key PRAGMA state cannot be decided from a schema declaration alone.
Analysis does not assume any of those runtime facts.

#### Deferred column additions

This increment does not implement all ADD COLUMN definitions:

- PostgreSQL 15–17 accepts an inline `PRIMARY KEY NULL` when adding a column
  and makes the column NOT NULL. Analysis currently reports
  `add_column_nullability` and leaves the statement unapplied; this version
  difference is tracked in [#2110](https://github.com/kazuk/sql-fun/issues/2110).
- GENERATED expressions remain explicitly unimplemented and can terminate
  analysis ([#1060](https://github.com/kazuk/sql-fun/issues/1060)). Their row
  references need the appropriate prospective table state.
- IDENTITY declarations remain explicitly unimplemented and can terminate
  analysis ([#1061](https://github.com/kazuk/sql-fun/issues/1061)); their sequence
  options and dependent objects are not supplied by ordinary-column analysis.
- Constraint modifiers beyond the retained deferrability of primary and
  unique keys remain [#563](https://github.com/kazuk/sql-fun/issues/563). The existing CREATE
  [declaration limitations](create-table.md#remaining-declaration-limitations)
  also apply to the corresponding added-column definitions.
- PostgreSQL processes column removals before additions in one statement.
  For example, `ADD COLUMN b integer, DROP COLUMN a` replaces `a` with `b`.
  Reusing the removed name creates a new column. If either action fails,
  later statements see the original table and indexes. General expression
  analysis across ALTER row states is tracked separately by
  [#1062](https://github.com/kazuk/sql-fun/issues/1062).
- Incompatible PostgreSQL foreign-key column types, for example adding
  `parent_id text REFERENCES parent(id)` when `parent.id` is integer, reach an
  unfinished diagnostic and can terminate analysis
  ([#1067](https://github.com/kazuk/sql-fun/issues/1067), shared reporting #523).
- SQLite declared type names currently require a matching analysis-catalog type.
  Legal arbitrary type strings, for example `ADD COLUMN b arbitrary_type_name`,
  can receive `column_type_not_found`; declaration affinity support remains
  [#1069](https://github.com/kazuk/sql-fun/issues/1069).
- SQLite CHECK expressions using the unimplemented comparison/arithmetic
  operator path remain [#504](https://github.com/kazuk/sql-fun/issues/504).
  Supported truth/null tests and logical expressions use SQLite truth semantics.

### Adding a constraint using an existing index

Schema analysis cannot apply PostgreSQL ADD CONSTRAINT with UNIQUE USING INDEX
or PRIMARY KEY USING INDEX. The statement fails during conversion from the
PostgreSQL parse tree, before catalog analysis.
[#1520](https://github.com/kazuk/sql-fun/issues/1520) tracks support for index
adoption.

### Changing existing PostgreSQL constraints

`ALTER TABLE t RENAME CONSTRAINT old_name TO new_name` changes the name of a
foreign key, CHECK, primary key or unique constraint. PostgreSQL 18 and later
also support named NOT NULL constraints. You can reuse the old name. Foreign
keys keep their referenced keys and trigger activation settings on both tables.

For primary keys and unique constraints, the backing index takes the new name
as well. The name must be free on the table and in the index's schema.
[ALTER INDEX](alter-index.md#rename) also renames the owning constraint.

Rename inherited CHECK and NOT NULL constraints on the parent. The change
applies to descendants, including partitions. `ONLY` cannot exclude a child
that must receive the change. A conflicting name on a descendant prevents
the entire rename.

Renaming a partitioned table's primary key or unique constraint also renames
its backing index. The partition indexes keep their own names and stay
attached to the parent index.

`ALTER CONSTRAINT` resolves the named constraint and analyzes changes to
foreign-key deferrability and initial timing. `VALIDATE CONSTRAINT` accepts
foreign keys and CHECK constraints, and named NOT NULL constraints on
PostgreSQL 18. Validation of an already validated constraint is a no-op.
A NOT ENFORCED constraint cannot be validated.

`DROP CONSTRAINT` resolves the target and retains RESTRICT or CASCADE.
`IF EXISTS` permits the indicated missing table or constraint. Name lookup
uses the names retained from the schema declarations. PostgreSQL-generated
names absent from those declarations are not reconstructed.

During schema loading, these commands update the retained constraint for later
statements. A validated named NOT NULL constraint contributes to query result
nullability. Dropping a primary key preserves its column's existing NOT NULL
property. Validation updates schema metadata without reading stored rows.
Supported mixed operations follow PostgreSQL's execution phases. For example,
DROP runs before adding a constraint with the same name, and VALIDATE can
then validate the replacement. A rejected operation leaves the entire
statement unapplied. State-changing statements are recorded in applied source
history.

Dropping a primary key or unique constraint removes its registered backing
index. An independently created index on the same columns remains available.
Dropping a key with RESTRICT is rejected if an ordinary foreign key depends on
its backing index. CASCADE removes foreign keys bound to that index, including references
from other schemas. Foreign keys bound to another index remain in the catalog.

PostgreSQL rejects foreign-key declarations with a missing target table,
missing target column, or no eligible unique key. A rejected declaration
leaves the analysis catalog unchanged.

An omitted referenced column list uses the retained non-deferrable primary key.
An explicit list can use an eligible immediate unique index even if a
deferrable key covers the same columns. When multiple
eligible catalog indexes match an explicit list, analysis reports
[foreign_key_supporting_index_ambiguous](../../diagnostics/foreign_key_supporting_index_ambiguous.md)
and selects the earliest eligible index created by the supplied schema DDL.
Eligible indexes include those backing unnamed primary key and unique
constraints. PostgreSQL instances with different migration or index creation
histories can select different indexes, which can change the outcome of
RESTRICT and CASCADE.

PostgreSQL `PERIOD` foreign keys do not contribute index dependencies to these drops
([#887](https://github.com/kazuk/sql-fun/issues/887)). Inheritance and
partition propagation remain [#546](https://github.com/kazuk/sql-fun/issues/546).
PostgreSQL 18 ALTER CONSTRAINT enforcement and inheritance attribute changes
remain [#887](https://github.com/kazuk/sql-fun/issues/887).

### Adding table CHECK constraints

`ADD [CONSTRAINT name] CHECK (condition)` retains the analyzed expression and
its target-column bindings. Multiple unnamed checks remain distinct. NO INHERIT
and NOT VALID are retained; NOT VALID describes omitted validation of existing
rows, not permission to accept an invalid expression. Analysis does not inspect
live rows. CHECK is not deferrable. On PostgreSQL 18, CHECK NOT ENFORCED
retains the expression and records the constraint as unvalidated. ADD CONSTRAINT
also retains named NOT NULL declarations (including NOT VALID), WITHOUT OVERLAPS
keys, and PERIOD foreign-key bindings for subsequent schema analysis. Enforcement
and inheritance attribute changes remain [#887](https://github.com/kazuk/sql-fun/issues/887).

In PostgreSQL 18.1, a primary key had already created a NOT NULL constraint for
the column. PostgreSQL still accepted a differently named NOT NULL constraint
with NOT VALID. Starting with
[PostgreSQL 18.2](https://www.postgresql.org/docs/18/release-18-2.html),
the supplied name must match the existing NOT NULL constraint name.
sql-fun targets the 18.2 and later behavior for PostgreSQL 18 analysis.
For primary-key columns and columns with an explicit NOT NULL constraint,
sql-fun reports an error when the names or settings are incompatible.
Reusing the existing name with compatible settings leaves the original
constraint in place, including when PostgreSQL assigned its name.
Name generation accounts for retained table constraints in the same schema.
If a domain constraint in that schema occupies the generated name,
sql-fun can infer a different name from PostgreSQL. See
[#548](https://github.com/kazuk/sql-fun/issues/548) for domain-constraint analysis.

An invalid CHECK leaves the entire ALTER statement unapplied. Column and table
renames update retained CHECK bindings. See [table CHECK rules](create-table.md#check-constraints)
for expression restrictions and NULL behavior. SQLite has no ADD CONSTRAINT
counterpart.

### Adding constraints using an existing index

PostgreSQL schema analysis supports `ADD [CONSTRAINT name] UNIQUE USING INDEX
index_name` and `ADD [CONSTRAINT name] PRIMARY KEY USING INDEX index_name`.
The index is resolved in the target table's schema and must belong to that
table. It must be an unowned, unique B-tree index with distinct simple column
keys, default key sorting, collation and operator class, and no predicate.
PostgreSQL prohibits adoption on a partitioned table. PostgreSQL 16 and later
also reject `NULLS NOT DISTINCT` indexes for primary keys.

The constraint takes ownership of the existing index. An explicit constraint
name becomes the index name. When the constraint name is omitted, both objects
use the existing index name. The index keeps its included columns and settings.
Adding a primary key makes the key columns NOT NULL in subsequent analysis.
PostgreSQL checks the existing rows when needed. Dropping the constraint also
drops its backing index.

An adoption can share a statement with supported column additions,
column attributes, or other constraint changes. A subsequent `CLUSTER ON`
in the same statement uses the adopted index's new name. If the lookup
fails, the original index keeps its name and ownership.

### Column attributes

Schema analysis supports these operations on ordinary table columns:

- `SET NOT NULL` and `DROP NOT NULL`, including their effects on subsequent
  query result nullability. Dropping NOT NULL from a primary-key or identity
  column is rejected.
- `SET STATISTICS` with integer targets from `-1` through `10000`. `-1` restores
  the database default; higher targets are reduced to `10000` with a warning.
  The `DEFAULT` spelling requires an explicitly configured PostgreSQL version of
  17 or later.
- `SET` and `RESET` for `n_distinct` and `n_distinct_inherited`. RESET also
  accepts unknown or repeated option names as no-ops, as PostgreSQL does.
- `DROP EXPRESSION [IF EXISTS]` for stored generated columns. After removal,
  INSERT and UPDATE treat the column as an ordinary column. A virtual generated
  column cannot use this operation. PostgreSQL 18's `VIRTUAL` declaration syntax
  is recognized and version-gated; parsing it does not make DROP EXPRESSION
  applicable to virtual generated columns.

These operations can be combined in one ALTER TABLE statement. Analysis follows
PostgreSQL's operation phases: for example, combining SET NOT NULL and DROP NOT
NULL leaves the column NOT NULL regardless of their textual order. An invalid
operation leaves the catalog unchanged for the whole statement, and later
statements can still be analyzed. Analysis updates schema metadata; it does not
scan database rows to establish that existing values satisfy a new constraint.

Issue [#1057](https://github.com/kazuk/sql-fun/issues/1057) tracks
combinations with column type changes. Analysis does not yet support combining
these operations with other ALTER commands or changing a generation expression
with `SET EXPRESSION`. Other gaps for ordinary tables include storage
and compression changes. See [foreign tables](#foreign-tables) for foreign
column options. Analysis also cannot apply column attributes through
ALTER INDEX.
Version-dependent validation for custom PostgreSQL version identifiers remains
unimplemented. See [inheritance](#inheritance-and-typed-tables) for changes to
nullability. These rules do not cover partitions.

### Column type analysis

Standalone semantic analysis of PostgreSQL `ALTER [COLUMN] name [SET DATA]
TYPE type [COLLATE collation] [USING expression]` retains the resolved table
and column, original definition, requested type and modifiers, collation lookup,
and value/default conversion outcomes. Without USING, the old value must permit
assignment conversion. USING refers to the original row, including when several
columns change in one statement. Existing defaults are checked independently;
USING does not convert a default. Repeated type changes for one column are
rejected. Invalid or unresolved COLLATE annotations inside USING also make the
operation locally invalid, even when its result type is known.
Already supported column-attribute operations can accompany a type
change.

This analysis does not apply the change to the schema catalog. Schema-file
application, checking and rebuilding dependent CHECK constraints, foreign keys,
generated columns, views and other dependent definitions remain unimplemented
([#1057](https://github.com/kazuk/sql-fun/issues/1057)). Successful local analysis
does not guarantee successful application: a dependency can cause a later
rejection. Index compatibility and rebuild analysis are tracked separately in
[#1058](https://github.com/kazuk/sql-fun/issues/1058).

With the SQLite feature, the parser-retained `ALTER COLUMN old TO new
column-definition` extension retains its source binding and requested definition
but is rejected as unsupported SQLite engine syntax. Analysis does not synthesize
a table-rebuild migration.

### Rename a constraint

PostgreSQL accepts `ALTER TABLE … RENAME CONSTRAINT … TO …`, but
[schema analysis stops at this statement](https://github.com/kazuk/sql-fun/issues/1861).
When you [rename the backing index](alter-index.md) of a primary key or
unique constraint, analysis tracks the new constraint name. For deferrable
keys, the internal recheck trigger keeps its activation mode.

### Rename table

`ALTER TABLE … RENAME TO …` updates the analysis catalog for later statements in
explicitly supplied schema files. The new name stays in the resolved table's
schema; table, column, and result metadata remain available through the new
name. Previously analyzed views and resolved dependencies follow the renamed
table. Independent index and sequence names keep their existing names. The old
table name becomes available for a new declaration.

Analysis retains rejected renames and their diagnostics without changing the
catalog. PostgreSQL `IF EXISTS` skips an absent table. SQLite support requires
the `sqlite` feature and uses its case-insensitive identifier rules.

Foreign keys retain the referenced relation chosen when they were analyzed,
including unqualified references; a later search-path change does not change
that binding. Explicit SQLite `legacy_alter_table`/`foreign_keys` PRAGMA changes
remain unmodeled for rename propagation
([#811](https://github.com/kazuk/sql-fun/issues/811)).

In SQLite, renaming a table or column can leave references unchanged in
[views](https://github.com/kazuk/sql-fun/issues/1814) and
[triggers on other tables](https://github.com/kazuk/sql-fun/issues/1815).

### Rename column

In SQLite, a column rename updates explicit foreign key references, including
when the child table is declared before the parent. For example, after both
tables are created, or an existing table is renamed to the referenced name,
renaming `parent.id` to `new_id` changes `REFERENCES parent(id)` to
`REFERENCES parent(new_id)`. The child column keeps its name.

When a forward reference binds after table creation or rename, sql-fun reports
missing referenced columns or an ineligible parent key. The table still becomes
available under the referenced name and the foreign key stays linked to it. A difference
in column types or affinities alone does not produce a diagnostic.

`ALTER TABLE … RENAME [COLUMN] old_name TO new_name` changes the column name for
later statements in explicitly supplied schema files. The column keeps its
position, type, nullability, defaults and other analyzed attributes. Retained
constraints, foreign keys, index references and dependent query bindings follow
the column; independently named objects and explicit query aliases keep their
names. PostgreSQL view output names remain fixed.

An absent source column or occupied destination produces a diagnostic and leaves
the catalog unchanged. PostgreSQL rejects renaming a column to itself and
supports `IF EXISTS` for an absent table. SQLite accepts same-name renames and
uses case-insensitive identifier lookup. A SQLite view can keep its old output
name after a source column is renamed. Analysis can also miss ambiguous
references in the view ([#1814](https://github.com/kazuk/sql-fun/issues/1814)).
SQLite rename analysis also has limitations for implicit output names
derived from expressions such as `a+1`
([#867](https://github.com/kazuk/sql-fun/issues/867)) and wildcard outputs
when a rename changes which columns match in a `NATURAL JOIN`
([#868](https://github.com/kazuk/sql-fun/issues/868)).

Propagation covers dependencies already retained by semantic analysis. This
includes table-level CREATE TABLE foreign keys: both named and unnamed composite
foreign keys retain their resolved relation and column bindings. Inheritance and
partition analysis ([#546](https://github.com/kazuk/sql-fun/issues/546)) remains
separate work; dependencies not yet analyzed cannot participate in renaming.

## PostgreSQL trigger and rule activation

Schema analysis tracks named trigger and rule activation changes on tables.
`ENABLE` selects ordinary activation, `DISABLE` turns activation off,
`ENABLE REPLICA` selects replica activation, and `ENABLE ALWAYS` selects both
ordinary and replica activation. The definitions remain available to subsequent
schema statements. A compound alteration that fails leaves their previous
activation modes in effect. Combining activation with `DROP COLUMN CASCADE`
can remove a trigger before PostgreSQL looks up the activation target.
Analysis of this combination depends on
[DROP COLUMN mixed-operation support](https://github.com/kazuk/sql-fun/issues/1077).

PostgreSQL rejects these activation changes on views and materialized views.
PostgreSQL accepts trigger activation changes on foreign tables. Use either
`ALTER FOREIGN TABLE` or `ALTER TABLE` to change a named trigger or the
user-defined triggers on a foreign table. Rule activation is invalid on
foreign tables.

`TRIGGER USER` selects user-defined triggers, including constraint triggers.
`TRIGGER ALL` also selects internal triggers on the target table. Changing
internal triggers in PostgreSQL requires superuser privileges.

Schema analysis derives internal triggers from the constraints in your DDL.
For example, disabling all triggers on the referencing table disables its
foreign key checks. The actions on the referenced table remain enabled
unless you disable them there too. A self-referencing foreign key has both
sets of triggers on the same table. Deferrable primary and unique keys also
have internal triggers that recheck uniqueness.

PostgreSQL assigns physical names to internal triggers when it creates them.
Schema analysis cannot recover these names from DDL. If you specify a name
that does not match a declared trigger, analysis reports that the trigger
was not found, even if that name exists on your server.

Adding an [exclusion constraint](create-table.md#postgresql-exclusion-constraints)
creates its backing index. Renaming either object renames both and preserves
the internal trigger mode for a deferrable constraint. Drop the constraint
to remove the index and its trigger. Reusing the name creates a new constraint
with its own trigger state.

Analysis can stop at a
[foreign key declared `NOT ENFORCED`](https://github.com/kazuk/sql-fun/issues/887).
Schema analysis of partition trigger clones is tracked in
[#546](https://github.com/kazuk/sql-fun/issues/546).

## Dialect and engine-specific behavior

The column-attribute operations above are PostgreSQL operations. Table and
column renames also have SQLite paths behind the `sqlite` feature, with the
dialect-specific behavior and unsupported propagation cases described above.
Other ALTER TABLE grammar may be retained without completed semantic or catalog
application. In particular, successful ADD COLUMN application remains tracked in
[#528](https://github.com/kazuk/sql-fun/issues/528). Column type changes have the
analysis-only support and application limitations described above.
PostgreSQL 18 constraint enforcement/inheritance transitions remain
unimplemented ([#887](https://github.com/kazuk/sql-fun/issues/887)).

### Column removal analysis

Standalone analysis of PostgreSQL and SQLite `ALTER TABLE ... DROP COLUMN`
resolves the table and column and distinguishes locally applicable, skipped
and rejected operations. PostgreSQL supports table/column IF EXISTS,
RESTRICT/CASCADE, repeated removals and combinations with supported column
attributes. SQLite uses case-insensitive column lookup. It rejects removal of
its final non-generated column or a column required by a retained key, index,
CHECK or trigger on the same table. SQLite can detect index dependencies when
the caller supplies index metadata explicitly. Analysis of SQLite `CREATE INDEX`
and `DROP INDEX` statements is tracked in
[#552](https://github.com/kazuk/sql-fun/issues/552). Analysis can miss references in
[views](https://github.com/kazuk/sql-fun/issues/1814) or
[triggers on other tables](https://github.com/kazuk/sql-fun/issues/1815).
An inline CHECK on the removed SQLite column is
removed with that column. A view's `SELECT *` requires later output
reconstruction rather than rejection merely because its expansion contains the
removed column.

Retained `JOIN ... USING` keys are column dependencies even when the query
projects only other columns.

Known dependency decisions distinguish PostgreSQL automatic removal, explicit
CASCADE and rejection. A PostgreSQL view's whole-row reference does not by
itself depend on every current column; selecting a field from that row depends
on the selected column. This analysis is limited by retained catalog information;
column-specific sequence ownership remains [#545](https://github.com/kazuk/sql-fun/issues/545)
and unbound generation-expression analysis remains
[#1062](https://github.com/kazuk/sql-fun/issues/1062). Unknown dependencies are not
proof that a removal is safe. Other mixed ALTER command groups remain
unimplemented ([#1077](https://github.com/kazuk/sql-fun/issues/1077)).

When loading PostgreSQL schemas, later queries see the surviving columns
after a successful removal. Dependent indexes on a removed column disappear.
SQLite catalog application and complete dependency handling remain tracked
in [#1076](https://github.com/kazuk/sql-fun/issues/1076).

### PostgreSQL row-level security

`ALTER TABLE` supports `ENABLE`, `DISABLE`, `FORCE` and `NO FORCE ROW LEVEL
SECURITY`. Analysis resolves the target table and retains the operation and its
applicability. Schema loading applies the changes before subsequent analysis.
New tables start with row security disabled and not forced. The statement must
specify `ALTER TABLE`: using `ALTER VIEW`, `ALTER SEQUENCE` or `ALTER INDEX`
against a table produces `row_security_requires_table` and leaves it unchanged.

ENABLE/DISABLE and FORCE/NO FORCE change independent flags. FORCE can be set
while row security is disabled; DISABLE does not clear FORCE. Multiple
row-security actions in one statement are applied in order. Changing a parent
table does not propagate these flags to inherited tables or partitions.

A missing table produces `table_not_found`, unless `IF EXISTS` skips it. An
existing relation of another kind, such as a view, also produces
`table_not_found`, including with `IF EXISTS`. Rejected or skipped alterations
do not change the catalog.

You can combine row-security actions with other supported changes in one
statement. For example, this statement enables row security and makes
column `a` required. If either change fails, neither takes effect.

```sql
ALTER TABLE t ENABLE ROW LEVEL SECURITY, ALTER COLUMN a SET NOT NULL;
```

The limits on other actions still apply. In particular, you cannot combine
row-security actions with a column type change
([#1057](https://github.com/kazuk/sql-fun/issues/1057)).

These flags are schema metadata. Analysis does not evaluate policies or runtime
permissions, filter result rows, or change result-column types and nullability.

### PostgreSQL replica identity

`ALTER TABLE` supports `REPLICA IDENTITY DEFAULT`, `FULL`, `NOTHING`, and
`USING INDEX`. New tables start in DEFAULT mode. DEFAULT uses the primary
key if one exists. FULL identifies the old row by all its columns, and
NOTHING records no old-row identity. These settings describe schema metadata
for logical replication and leave query result columns unchanged.

The named index must belong to the target table and be unique, immediate,
non-partial, and free of expression keys. Every key column must be marked
NOT NULL. Nullable INCLUDE columns are permitted. The index name is looked up
in the table's schema. DROP NOT NULL on a selected key column produces
[alter_column_replica_identity](../../diagnostics/alter_column_replica_identity.md).
A missing or ineligible index leaves the catalog
unchanged. Dropping the selected index with [DROP INDEX](drop-index.md)
or a supported constraint drop
clears the association and leaves the configured mode as USING INDEX. Changing
a partitioned parent affects only that parent.

Repeated replica-identity changes in one ALTER TABLE statement apply in order.
PostgreSQL checks the identity index after adding constraints and applying
`SET NOT NULL`, even when `REPLICA IDENTITY` appears first. For example, if
`items_key` is a unique index on `items(id)`, you can write

```sql
ALTER TABLE items REPLICA IDENTITY USING INDEX items_key,
    ALTER COLUMN id SET NOT NULL;
```

You can also name the index created by `ADD CONSTRAINT items_key UNIQUE (id)`
in the same statement. Conversely, `DROP NOT NULL` runs before identity changes.
Switching to `FULL` in the same statement cannot release a selected key for
`DROP NOT NULL`. If either action fails, neither change takes effect.

For materialized-view
targets and their index diagnostics, see
[ALTER VIEW](alter-view.md#postgresql-materialized-view-replica-identity).

### PostgreSQL table partitions

`ATTACH PARTITION` associates an existing table with a partitioned table.
The child keeps its identity and column order. Analysis checks columns by
name and checks the bound against the partition strategy and key types.
It does not evaluate expressions, scan rows or compare bound values for
ordering or overlap.

You can attach an existing foreign table. It keeps its server and options.
A unique index or a foreign key on the parent prevents attachment.
Nonunique parent indexes do not create indexes on the foreign table.
Parent row triggers are cloned on attachment. A local trigger with the
same name prevents attachment. Other local triggers survive detachment.

While the foreign table is attached, you cannot add, drop, rename or
change the type of a column directly on it. You cannot add an inheritance
parent or remove a CHECK or NOT NULL requirement inherited from the
partitioned table. You can still change foreign table options.

`DETACH PARTITION` removes the link and bound. The child keeps its indexes
and retained constraints. Row triggers cloned from the parent are removed.
A successful `CONCURRENTLY` operation completes the detach. A default
partition prevents concurrent detach. For PostgreSQL 15–18, analysis retains
a local CHECK for LIST and RANGE bounds. PostgreSQL 19 no longer generates
that CHECK.

For HASH bounds, analysis does not retain a CHECK. Older PostgreSQL minor
releases did retain one. PostgreSQL corrected this behavior in the
following releases: [14.20](https://www.postgresql.org/docs/14/release-14-20.html),
[15.15](https://www.postgresql.org/docs/15/release-15-15.html),
[16.11](https://www.postgresql.org/docs/16/release-16-11.html). The fix
also appears in [17.7](https://www.postgresql.org/docs/17/release-17-7.html), and
[18.1](https://www.postgresql.org/docs/18/release-18-1.html). sql-fun does
not reproduce the retained CHECK from earlier affected minor releases.

`DETACH PARTITION ... FINALIZE` records the operation and target in the
parent's alteration history. Offline analysis does not simulate pending
transactions or require an interrupted operation.

### Other unimplemented alterations

The following retained PostgreSQL operations still have unimplemented paths.
The analysis-only capabilities above do not imply catalog application support.

| Operation | Missing behavior | Tracking issue |
| --- | --- | --- |
| DROP COLUMN | SQLite catalog application and complete dependent catalog changes; standalone analysis is described above | [#1076](https://github.com/kazuk/sql-fun/issues/1076) |
| ADD / SET / DROP IDENTITY | Identity-column transitions and sequence options | [#540](https://github.com/kazuk/sql-fun/issues/540) |

### Foreign tables

Schema analysis applies column additions, drops, renames, type changes,
defaults and nullability changes to later queries. It tracks CHECK constraints,
inheritance, owner changes and table and column options. A column rename
also changes its name in later option requests. Statistics targets and
distinct-value estimates are tracked per column. For example,
`ALTER FOREIGN TABLE remote_data OPTIONS (SET source 'archive')` requires an
existing option named `source`. Use `ADD` to introduce one. The analyzer
does not run wrapper-specific option validators. You can specify column
options in `ADD COLUMN` and change them later with `ALTER COLUMN ... OPTIONS`.

`SET STORAGE` records the column's storage strategy. PostgreSQL rejects
`SET COMPRESSION` on foreign tables. A CHECK can reference a column added
later in the same statement. Explicit CHECK names must be unique across
column and table declarations.

Dropping a column automatically removes CHECK constraints that reference
it. A dependent generated column or view prevents the drop unless you
specify `CASCADE`, which removes those objects too.

A missing target with `IF EXISTS` leaves the schema unchanged. A local
table with the same name still produces a diagnostic. If a command fails,
earlier changes in the same statement are discarded.

Adding a column to a foreign parent changes the columns returned by
`SELECT *` on its ordinary and foreign [children](#inheritance-and-typed-tables).
A type change that reaches an ordinary child cannot be applied until
[ordinary table type changes](#column-type-analysis) are supported.

ALTER TYPE's composite-type
analysis has its own [unsupported
analysis](create-type.md#dialect-and-engine-specific-behavior).

## Diagnostics

- [add_column_nullability](../../diagnostics/add_column_nullability.md): an added
  column has conflicting NULL/NOT NULL declarations.
- [add_column_default](../../diagnostics/add_column_default.md): an added default
  is not a resolved scalar assignment to the declared column type.
- [add_column_primary_key](../../diagnostics/add_column_primary_key.md): an
  addition would introduce a second primary key.
- [add_column_sqlite_key](../../diagnostics/add_column_sqlite_key.md): SQLite
  ADD COLUMN requests PRIMARY KEY or UNIQUE.
- [check_boolean_type](../../diagnostics/check_boolean_type.md): a CHECK boolean
  operand has an incompatible PostgreSQL type.
- [check_boolean_literal](../../diagnostics/check_boolean_literal.md): a CHECK
  uses invalid PostgreSQL boolean literal input.
- [check_expression_placement](../../diagnostics/check_expression_placement.md):
  a CHECK contains a prohibited expression form.
- [check_parameter](../../diagnostics/check_parameter.md): a CHECK uses a bind
  parameter.
- [check_deferrability](../../diagnostics/check_deferrability.md): a CHECK
  requests deferral.
- [check_duplicate_name](../../diagnostics/check_duplicate_name.md): a CHECK
  repeats an explicit PostgreSQL constraint name.
- [relation_not_found](../../diagnostics/relation_not_found.md): a required
  table target cannot be resolved.
- [column_not_found_in_table](../../diagnostics/column_not_found_in_table.md): a
  required column binding fails.
- [column_already_exists](../../diagnostics/column_already_exists.md): a
  requested destination column name is occupied.
- [conflicting_creation](../../diagnostics/conflicting_creation.md): a table
  rename destination, retained constraint or implicit index conflicts with an
  existing identity.
- [alter_column_definition_syntax](../../diagnostics/alter_column_definition_syntax.md):
  SQLite does not execute the retained column replacement extension.
- [alter_column_duplicate_type](../../diagnostics/alter_column_duplicate_type.md):
  a column has repeated type changes in one statement.
- [alter_column_type_conversion](../../diagnostics/alter_column_type_conversion.md):
  a row value cannot be assigned to the destination type.
- [alter_column_set_default](../../diagnostics/alter_column_set_default.md)
  The default expression is unresolved, prohibited or incompatible with the
  column type.
- [alter_column_identity_default](../../diagnostics/alter_column_identity_default.md)
  SET DEFAULT and DROP DEFAULT cannot change an identity column.
- [alter_column_generated_default](../../diagnostics/alter_column_generated_default.md)
  SET DEFAULT and DROP DEFAULT cannot change a generated column.
- [alter_column_default_conversion](../../diagnostics/alter_column_default_conversion.md):
  the existing default cannot be assigned to the destination type.
- [alter_column_using_expression](../../diagnostics/alter_column_using_expression.md):
  USING contains a prohibited expression or unresolved reference.
- [alter_column_invalid_typmod](../../diagnostics/alter_column_invalid_typmod.md):
  the requested type modifier is invalid.
- [alter_column_missing_relation](../../diagnostics/alter_column_missing_relation.md):
  a column-attribute target relation is absent.
- [alter_column_missing_column](../../diagnostics/alter_column_missing_column.md):
  a column-attribute target column is absent.
- [alter_column_primary_key](../../diagnostics/alter_column_primary_key.md):
  DROP NOT NULL would remove primary-key nullability.
- [alter_column_identity](../../diagnostics/alter_column_identity.md): DROP NOT
  NULL would remove identity-column nullability.
- [alter_column_not_stored_generated](../../diagnostics/alter_column_not_stored_generated.md):
  DROP EXPRESSION is requested for an ineligible non-stored-generated column.
- [alter_column_virtual_generated](../../diagnostics/alter_column_virtual_generated.md):
  a checked operation is inapplicable to a virtual generated column.
- [alter_column_statistics_too_low](../../diagnostics/alter_column_statistics_too_low.md):
  a statistics target is below -1.
- [alter_column_statistics_reduced](../../diagnostics/alter_column_statistics_reduced.md):
  a statistics target above 10000 is clamped, with a warning.
- [alter_column_version](../../diagnostics/alter_column_version.md): SET
  STATISTICS DEFAULT is not established as supported by the explicitly
  configured version.
- [alter_column_unknown_option](../../diagnostics/alter_column_unknown_option.md):
  SET names an unsupported column option.
- [alter_column_duplicate_option](../../diagnostics/alter_column_duplicate_option.md):
  SET repeats a column option.
- [alter_column_invalid_option](../../diagnostics/alter_column_invalid_option.md):
  a supplied column-option value is invalid.
- [alter_column_reset_value](../../diagnostics/alter_column_reset_value.md):
  RESET incorrectly supplies a value.
