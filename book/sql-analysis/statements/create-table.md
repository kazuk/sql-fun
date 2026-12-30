# CREATE TABLE / CREATE TABLE AS

A PostgreSQL table introduces a composite row type.

## Overview

CREATE TABLE analysis checks column declarations in written order and analyzes
attributes, types, defaults, nullability, generated and identity settings and
supported constraints. Applicable definitions enter the analysis catalog for
later statements; no table is created in a database. [Shared creation
conflicts](../statements.md) explain namespaces and IF NOT EXISTS behavior.

```sql
CREATE TABLE public.items (id integer PRIMARY KEY, label text);
```

For PRIMARY KEY and UNIQUE constraints added by CREATE TABLE or ALTER TABLE,
sql-fun tracks the default operator class selected for each index key.
Ordinary constraints use B-tree. Supported `WITHOUT OVERLAPS` constraints
use GiST. See [Dropping an operator family](operator-families.md) for
the effect on the constraint and its index.

sql-fun tracks backing indexes even when you omit constraint names. It does
not infer PostgreSQL-generated index names. If several eligible indexes match
an explicit list of referenced columns, sql-fun
[warns about the ambiguity](../../diagnostics/foreign_key_supporting_index_ambiguous.md)
and selects the earliest eligible index created by the supplied schema DDL.
A different migration history can change which index PostgreSQL selects.

For an ordinary PostgreSQL `CREATE TABLE` in a project schema dump, use a
dump that matches the selected datasource. With `database-name = "db"`,
`CREATE TABLE db.public.items (id integer)` creates the same catalog entry
as `CREATE TABLE public.items (id integer)`. An unknown database qualifier
produces `unknown_database`. The rejected statement leaves the catalog
unchanged and analysis continues with the next statement.

The same `database-name = "db"` setting lets a column use `db.public.mood`
or `db.public.mood[]` for the local type `public.mood` or its array. If
`database-name` is omitted or the qualifier names another database, analysis
reports `column_type_not_found` and skips the table. This also applies to
databases listed in `related-database-names`.

PostgreSQL primary-key columns receive non-null metadata. Named and unnamed
table-level foreign keys, including composite keys, retain source columns,
selected referenced relation and target columns. Omitting referenced columns
uses the referenced primary key when available. Missing referenced objects
produce diagnostics; rejected declarations do not become available to later
schema analysis. Original declaration type modifiers and explicit
declaration collations are checked separately from the column type; see
[types and casts](../expressions/types-and-casts.md) and
[COLLATE](../expressions/collate.md).

In PostgreSQL, a generated expression can reference ordinary columns
declared before or after it in the same table. For example,
`CREATE TABLE t (g integer GENERATED ALWAYS AS (id + 1) STORED, id integer)`
is supported. A generated expression cannot contain a subquery or
reference itself or another generated column.

### Explicit nullability

PostgreSQL rejects a column with both explicit `NULL` and `NOT NULL`.
On PostgreSQL 18 and later, an inline `PRIMARY KEY` also conflicts with an
explicit `NULL`; on PostgreSQL 15–17 the declaration is accepted. A
table-level `PRIMARY KEY` with explicit `NULL` is accepted. When PostgreSQL
accepts an explicit `NULL` overridden by a primary key, sql-fun warns that the
column is effectively `NOT NULL`. SQLite permits both `NULL` and `NOT NULL`;
its column remains `NOT NULL` in either order.

### PostgreSQL serial columns

Schema loading accepts `smallserial`/`serial2`, `serial`/`serial4`, and
`bigserial`/`serial8` in CREATE TABLE column declarations. Later queries see
`smallint`, `integer`, and `bigint`, respectively. Serial columns are implicitly
NOT NULL and have a sequence-backed default; serial alone does not declare a
primary key or uniqueness. Written key constraints still apply.

The generated sequence is registered in the analysis catalog with a dependency
on its column. Analysis does not execute `nextval` or allocate database values.
See [sequences](sequences.md) for sequence-option limitations.
Serial is declaration shorthand, so it is not added
as a general cast or function-signature type. A quoted lowercase `"serial"`
declaration has the same meaning; qualified names and differently cased quoted
names use ordinary type lookup. Invalid serial declarations report specific diagnostics:

- Arrays: [serial_array](../../diagnostics/serial_array.md).
- Type modifiers: [serial_modifier](../../diagnostics/serial_modifier.md).
- Explicit NULL: [serial_nullable](../../diagnostics/serial_nullable.md).
- Explicit DEFAULT: [serial_default_conflict](../../diagnostics/serial_default_conflict.md).
- IDENTITY: [serial_identity_conflict](../../diagnostics/serial_identity_conflict.md).
- Generated expressions: [serial_generated_conflict](../../diagnostics/serial_generated_conflict.md).

### PostgreSQL identity sequences

An applicable CREATE TABLE with a `GENERATED ALWAYS AS IDENTITY` or
`GENERATED BY DEFAULT AS IDENTITY` column registers its sequence in the
analysis catalog. Later statements can refer to it by its PostgreSQL name.
The default name is based on the table and column, such as
`public.items_id_seq` for `public.items.id`, with PostgreSQL identifier
clipping and suffixes for occupied names.

Use `SEQUENCE NAME` within the identity options to specify a name. An
unqualified name uses the table's schema. By default the identity column
owns the sequence. See [sequences](sequences.md) for supported operations.

For an explicit sequence name, a database qualifier must match the explicitly
configured database name. See
[qualified names](../expressions/names.md).

If the sequence name specifies another schema, PostgreSQL searches that schema
for a table or ordinary view with the same local name. The relation must have
a column with the same name. The search path cannot supply a substitute. For
example, given `b.items(id integer)`, this declaration creates a sequence
owned by `b.items.id` while `a.items.id` remains the identity column.

```sql
CREATE TABLE a.items (
  id integer GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME b.custom_seq)
);
```

Dropping `a.items` leaves `b.custom_seq` in place. Dropping `b.items`
removes it. Although PostgreSQL 15–19 accept this declaration,
`INSERT INTO a.items DEFAULT VALUES` fails with SQLSTATE `XX000`.
sql-fun does not simulate runtime value generation.

An ordinary view named `b.items` with an output column named `id` also
works in place of the matching table. The column name must match, even if
its position differs. The identity declaration stays on `a.items.id`.
Dropping `a.items` leaves the sequence in place. Dropping the view removes
the sequence. You cannot drop the sequence directly, even with `CASCADE`,
or change its ownership with `OWNED BY`.

### CHECK constraints

Named and unnamed table and inline column CHECK constraints are analyzed against
all declared columns, including columns written after the constraint. Inline
CHECK remains attached to its declared column and may reference other columns.
PostgreSQL requires a boolean expression; NULL and valid unknown boolean strings
are accepted. A CHECK permits NULL results and does not imply NOT NULL column
metadata. Subqueries,
aggregates, window functions, set-returning expressions and bind parameters
are rejected. Failed definitions do not enter the analysis catalog.

```sql
CREATE TABLE bounds (
    low integer CONSTRAINT ordered CHECK (low < high) NO INHERIT,
    high integer
);
```

Constraint names, NO INHERIT and applicable explicit enforcement choices are
retained. CREATE table-level CHECK accepts NOT VALID but records it as validated;
ALTER ADD CHECK NOT VALID instead retains an unvalidated constraint.
CHECK is not deferrable. Child tables inherit applicable CHECK constraints
unless declared NO INHERIT. PostgreSQL 18 CHECK NOT
ENFORCED retains the bound expression and records it as unvalidated.
SQLite table and inline CHECK
constraints use SQLite truth values rather than PostgreSQL boolean coercion.
SQLite CHECK constraints using ordinary comparison/arithmetic operators can still
reach the shared unimplemented
operator path ([#504](https://github.com/kazuk/sql-fun/issues/504)); supported
truth/null tests and logical expressions can bind multiple row columns.
Analysis does not execute
checks against database rows or infer an implicit index. Ordinary ALTER ADD
COLUMN and supported inline CHECK use the
[documented addition scope](alter-table.md#adding-columns); GENERATED, IDENTITY
and other deferred declarations remain distinct from CREATE support.

PostgreSQL column defaults, generation expressions, and CHECK constraints
can depend on a named type even when no column uses that type. For example,
a CHECK expression containing `NULL::status[]` depends on the generated
array type and can prevent `DROP TYPE status RESTRICT`.

### CREATE TABLE AS

The PostgreSQL table-as path analyzes its query and derives ordered columns. A
supplied column-name list renames outputs by position; too many names or
duplicate outputs are diagnosed. Ordinary CREATE TABLE AS publishes a table
definition. The materialized-view variant retains the analyzed query as a
materialized view. After loading, its columns can be looked up by their output
names, with their analyzed types and available inferred nullability. A renamed
output is found under its new name; an absent column has no definition.
Inferred nullability describes the query result, rather than a database NOT NULL
constraint on the materialized view. Neither operation executes the query or
populates rows; a WITH NO DATA spelling does not turn static analysis into data
loading.

## Dialect and engine-specific behavior

SQLite CREATE TABLE has a dedicated conversion and analysis path behind the
sqlite feature, including declared types and retained foreign-key declarations.
It does not use PostgreSQL assignment or implicit-cast rules. SQLite permits
repeated constraint names, but that remains unsupported by schema analysis;
repeated named table or inline CHECK constraints reach an explicit unimplemented
path
([#992](https://github.com/kazuk/sql-fun/issues/992)).
Automatically generated database index names are not inferred. SQLite CREATE
TABLE AS currently reaches an unimplemented table-query analysis path;
PostgreSQL table-as support does not establish SQLite support.

PostgreSQL 18 VIRTUAL declarations are
recognized and version-gated. Temporal and new constraint
enforcement/inheritance forms have retained syntax and explicit unsupported
paths; grammar acceptance is not full constraint validation.

### PostgreSQL inherited, typed and partitioned tables

After `CREATE TABLE ... PARTITION OF`, subsequent foreign keys can reference
the parent table's primary key or an eligible unique key.

`INHERITS` contributes parent columns in declaration order before new local
columns. Compatible same-name columns share a position. Incompatible types
or conflicting defaults without an explicit override can prevent creation.
`CREATE TABLE name OF composite_type` takes its column names, order and types
from the selected composite type. Column options can refine those declarations.
The table also retains type modifiers and explicit collations. For example,
a field declared as `varchar(4) COLLATE "C"` keeps both its length limit and
its collation.

```sql
CREATE TABLE events (id integer NOT NULL, label text) PARTITION BY RANGE (id);
CREATE TABLE recent PARTITION OF events FOR VALUES FROM (100) TO (MAXVALUE);
SELECT * FROM recent;
```

Here the result has the same two columns as the parent, including the
non-null `id`. Analysis binds partition keys against the effective row and
checks the bound form against LIST, RANGE or HASH. It checks tuple length,
MINVALUE and MAXVALUE placement and expression type compatibility.
Generated columns cannot be partition keys, including when referenced inside
a key expression. Partition bounds cannot contain query parameters.
An explicitly selected key collation or operator class is a dependency of
the partitioned table.

**Offline analysis does not evaluate partition expressions**, even constants.
It retains the supplied expressions and their analysis results. PostgreSQL
decides value equality, duplicate values, ordering, range validity and overlap
between partitions. A successful analysis makes no guarantee about these
properties.

Schema analysis retains UNLOGGED, ON COMMIT and storage options. See
[tablespace placement](tablespaces.md#placement) for the TABLESPACE clause.
ON COMMIT requires a temporary table. Partitioned parents accept an explicit
table access method with `USING` starting in PostgreSQL 17. Storage option
values such as `fillfactor` are left to the access method.
Physical placement, transaction-end
actions and server-specific storage behavior are outside offline analysis.

### PostgreSQL exclusion constraints

An `EXCLUDE` constraint compares columns or expressions with the operators
specified by `WITH`. For example, this declaration prevents overlapping
active bookings.

```sql
CREATE TABLE booking (
    period int4range,
    active boolean,
    CONSTRAINT no_overlap EXCLUDE USING gist (period WITH &&)
        WHERE (active) DEFERRABLE INITIALLY DEFERRED
);
```

Analysis checks the index method, operator classes and comparison operators.
Each operator must commute with itself and belong to the selected operator
family as a search operator. An omitted method uses B-tree. Columns listed
in `INCLUDE` do not participate in comparisons. PostgreSQL checks the rows
at execution time.

On partitioned tables, every partition key must be a column compared for
equality by the constraint. A column listed only in `INCLUDE` does not count.
Hash and SP-GiST accept one comparison key. Hash also rejects `INCLUDE`.

### Remaining declaration limitations

SQLite declarations currently require named types to be present in the selected
analysis catalog. Legal arbitrary type strings such as `arbitrary_type_name`
can therefore receive `column_type_not_found`; SQLite affinity-based declaration
resolution remains [#1069](https://github.com/kazuk/sql-fun/issues/1069).

When `CREATE TABLE` or `CREATE TABLE AS` explicitly names a registered table
access method with `USING`, schema analysis tracks the dependency for
[DROP EXTENSION](drop-extension.md). A missing method or an index access
method rejects the declaration. Changing the method on an existing table
with `ALTER TABLE ... SET ACCESS METHOD` is tracked in
[#534](https://github.com/kazuk/sql-fun/issues/534).

Analysis does not yet retain and validate all constraint modifiers
([#563](https://github.com/kazuk/sql-fun/issues/563)). Gaps include initial
deferral, validation and NO INHERIT flags, NULLS NOT DISTINCT, included
columns, and constraint index and storage options. For foreign-key
eligibility, analysis retains whether PostgreSQL primary and unique keys
are deferrable. Retained foreign-key delete-column lists are supported
metadata; that does not complete the other modifiers. Column declaration
collations are analyzed as described above, but column compression and storage
attributes are not yet applied by CREATE TABLE analysis
([#564](https://github.com/kazuk/sql-fun/issues/564)).

### PostgreSQL 18 constraint declarations

Schema analysis retains named NOT NULL declarations and NO INHERIT. A
validated NOT NULL contributes to column nullability in later queries.
An unvalidated NOT NULL can coexist with NULLs in existing rows, so the
declaration alone does not establish a non-null query result.

For temporal primary and unique keys, WITHOUT OVERLAPS identifies the
final built-in range or multirange column, with a GiST supporting index. A PERIOD
foreign key binds to a matching temporal key on the referenced table.
PostgreSQL checks overlap and coverage against stored rows at execution time.
Analysis does not verify that the GiST operator family supplies the required
equality and overlap operators. General operator-family resolution is tracked
in [#797](https://github.com/kazuk/sql-fun/issues/797). User-defined range and
multirange type relationships remain [#517](https://github.com/kazuk/sql-fun/issues/517).

## Diagnostics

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
- [conflicting_creation](../../diagnostics/conflicting_creation.md): a table,
  relation identity or retained constraint name conflicts with an existing
  declaration.
- [column_type_not_found](../../diagnostics/column_type_not_found.md): a
  declared column type cannot be resolved.
- [relation_not_found](../../diagnostics/relation_not_found.md): a referenced
  relation cannot be resolved.
- [column_not_found_in_table](../../diagnostics/column_not_found_in_table.md): a
  retained foreign-key source or target column cannot be resolved.
- [foreign_key_referenced_primary_key_missing](../../diagnostics/foreign_key_referenced_primary_key_missing.md):
  an omitted foreign-key target list requires a primary key that is not
  available.
- [incompatible_engine_version](../../diagnostics/incompatible_engine_version.md):
  an implemented version gate rejects a PostgreSQL 18 feature for the explicitly
  selected version.

Declaration collation and expression diagnostics are described on their shared
pages.
