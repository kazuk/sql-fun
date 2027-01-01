# CREATE TYPE

## Overview

PostgreSQL enum declarations define a named type with labels in written order
for subsequent analysis. Composite declarations define named fields in written
order and check each field's type, including arrays and declaration modifiers.

```sql
CREATE TYPE public.item_state AS ENUM ('open', 'closed');
CREATE TYPE public.item_key AS (id integer, label text);
```

Composite field collations use the shared [declaration
COLLATE](../expressions/collate.md) validation. Failed field/type/collation
validation does not authorize publishing a usable composite definition.
Standalone composites participate in PostgreSQL relation/type namespace
conflicts; see the [creation policy](../statements.md).

## Dialect and engine-specific behavior

PostgreSQL analysis supports enum and composite declarations. SQLite has no
corresponding named enum or composite implementation. Defining a type does
not install database input/output functions or validate values at runtime.

In PostgreSQL schema and extension analysis, a shell declaration
(`CREATE TYPE name`) reserves the type name so its input and output functions
can declare it as an argument or result. A subsequent base definition
(`CREATE TYPE name (...)`) requires `INPUT` and `OUTPUT` and makes the
completed type and its `name[]` array form available to subsequent analysis.
Analysis retains the names supplied in `INPUT`, `OUTPUT`, `RECEIVE`, `SEND`,
`TYPMOD_IN`, `TYPMOD_OUT`, `ANALYZE` (also spelled `ANALYSE`), and
`SUBSCRIPT` as opaque identifiers. The names keep their qualification and quoted
identifier values. Analysis skips routine lookup, existence checks, signature
checks, and internal ABI validation for these settings. PostgreSQL validates
the callbacks at execution. Ordinary SQL function calls use normal function
resolution. The opaque support-function names do not produce dependencies
on individual routine overloads in the catalog. See
[#1473](https://github.com/kazuk/sql-fun/issues/1473).

A shell cannot serve as a table column type. The schema catalog retains the
completed type's support-function names, category, preferred status, delimiter,
default, element type, collation capability, physical layout, and storage when
available. The analyzed declaration retains the written option order.

A `LIKE` clause resolves its source type using PostgreSQL type names and the
active search path. The resulting type inherits the source's internal length,
alignment, pass-by-value setting, and storage. Explicit settings override the
corresponding inherited values regardless of their order. Inherited values stay
unavailable when the source catalog lacks them. PostgreSQL validates the
physical layout at execution.

Array catalog names such as `_name` resolve to the same array as `name[]`
when that name is assigned in the active catalog. Schema qualification and the
search path apply. An explicit declaration can use an underscore-prefixed name.
When it occupies a generated array name, PostgreSQL assigns the array a
different catalog name. The element notation `name[]` still resolves that array.

An input routine can also introduce the shell through
[CREATE FUNCTION](create-function.md). The completed type keeps the identity
used by the support functions. Range type declarations remain unsupported.

SQLite/Turso CREATE/DROP TYPE
operations are separately listed in the [statement support
inventory](../statements.md#unimplemented-sqlite-and-turso-statement-analysis).

Enum casts currently resolve the enum type without validating literal label
text: for example, `'unknown'::public.item_state` does not receive a diagnostic
for an absent label. Individual enum-label references are not yet available
for deprecated-label linting
([#1084](https://github.com/kazuk/sql-fun/issues/1084)).

## Dropping types and domains

PostgreSQL `DROP TYPE` removes a declared type or domain from the analyzed
schema. `DROP DOMAIN` requires a domain. Names can be schema-qualified and
unqualified names follow the search path. `IF EXISTS` skips missing names.
A target of the wrong kind still prevents the statement from applying.
Builtin types, generated array types, and relation row types cannot be
dropped directly through these statements.

A base type declared with `ELEMENT` also depends on the selected named
element type. A `LIKE` declaration copies physical layout at declaration
time.

Dropping a type removes its generated array type. `RESTRICT` is the default
and rejects a drop if a registered dependent would survive it. `CASCADE`
also removes registered dependents whose removal is supported, such as a
domain declared over the dropped type or a column default that references
it. A dependent composite attribute is removed while the composite type
and its other attributes remain available. A base type declared with a
dependent `ELEMENT` is also removed if all required removals are supported.
A cascade also removes views with dependent output columns and named CHECK
constraints that reference the dropped type. It removes view column defaults
that reference the dropped type while preserving the views and their other
defaults.
A cascade removes dependent ordinary and generated columns and follows their
dependencies to constraints, indexes, views, and other generated columns. If a
required removal is unsupported, the drop is rejected before the schema changes.
A dependent routine overload is removed along with views that use it. Other
objects that reference the routine, such as column defaults, may remain in
the analyzed schema ([#1185](https://github.com/kazuk/sql-fun/issues/1185)).
When a cast depends on the type being dropped, `RESTRICT` rejects the drop
and `CASCADE` removes the cast. If the cast belongs to an extension,
`CASCADE` also removes the owning extension and its registered members from
the analyzed schema. The cast's other endpoint remains available unless it
is also removed by the cascade.
A cascade also removes dependent operator overloads and operator classes.
Unnamed inline CHECK constraints are also removed when they depend on a
dropped type or column. A cascade also removes triggers and ordinary rules
that reference the dropped type. Index expression and predicate dependencies
are tracked in
[#1508](https://github.com/kazuk/sql-fun/issues/1508).

A drop applies all its targets together to the active schema layer. Later
statements in that layer can recreate a type under the same name. A parent
layer still sees the definition it had before the drop.

## PostgreSQL base type settings changes

Schema and extension analysis supports `ALTER TYPE name SET (...)` on
completed PostgreSQL base types. A schema-qualified name selects the type
directly, and an unqualified name resolves through the active search path.

`RECEIVE`, `SEND`, `TYPMOD_IN`, `TYPMOD_OUT`, `ANALYZE`, and
`SUBSCRIPT` accept an opaque support-function name, or `NONE` to remove the
function. Subsequent analysis sees the replacement name or the cleared setting
in the effective catalog. As with a base type declaration, analysis preserves
the identifier without checking routine existence, binding an overload,
validating its signature or ABI, or adding a dependency on the routine. For
example, the bundled catalog supports analysis of this statement.

```sql
ALTER TYPE pg_catalog.varchar SET (RECEIVE = pg_catalog.varcharrecv);
```

`STORAGE` accepts `plain`,
`external`, `extended`, or `main`. Subsequent statements use the updated
storage setting. Fixed-size types require `plain`, and a type with a
non-plain setting cannot return to `plain`. If a statement repeats
`STORAGE`, each assignment is checked against the setting before the
statement and the last value takes effect. A rejected statement preserves
the type and its previous settings.

Builtin catalog entries can have unavailable settings. For example, the original
support-function name may be unavailable until a schema statement sets it or
explicitly clears it with `NONE`.

A catalog extracted before base type eligibility and storage metadata were
available may need a fresh extraction to analyze these alterations. PostgreSQL
enforces ownership and superuser requirements when executing the statement.

The schema catalog retains source locations in application order for
`ALTER TYPE ... OWNER TO` and for applied settings statements, including
changes that only assign or clear a support-function name. A type loaded from
an extracted catalog can accumulate ALTER locations even when its CREATE
location is unavailable.

`ALTER TYPE ... RENAME TO` changes the name in the schema catalog. Existing
references, including array references, follow the renamed type. This form
also accepts domains.

Existing casts remain associated with the renamed declaration. A new type
created under the retired name does not inherit those casts.

In PostgreSQL schema analysis, `ALTER TYPE name SET SCHEMA target_schema`
moves a type to an existing schema. Unqualified source names follow the
search path. The type and its generated array retain their local catalog names,
and existing references follow both to the destination. A move to the current
schema succeeds without changing the catalog. A name conflict for either
binding prevents the entire move. To move a generated array or a relation's
row type, move its owning type or relation. An incomplete shell cannot move.
PostgreSQL prohibits moves into or out of temporary and TOAST schemas.

For enums, `ALTER TYPE ... ADD VALUE` appends a label or inserts it next to
the label specified by `BEFORE` or `AFTER`. `RENAME VALUE` replaces a label
in its existing position. Later statements use the updated labels. A
rejected alteration or an addition skipped by `IF NOT EXISTS` preserves the
type and its history.

PostgreSQL ALTER TYPE operations that alter composite types remain unimplemented
and can terminate analysis
([#543](https://github.com/kazuk/sql-fun/issues/543)).

## Diagnostics

- [base_type_invalid_definition](../../diagnostics/base_type_invalid_definition.md)
  reports a rejected base definition or settings change. An existing shell
  remains available for
  a later valid completion.
- [conflicting_creation](../../diagnostics/conflicting_creation.md): the
  enum/composite identity conflicts with an existing object in the relevant
  namespace.
- [column_type_not_found](../../diagnostics/column_type_not_found.md): a
  composite field type cannot be resolved.

Explicit field collations can emit the shared collation lookup/capability
diagnostics.

## Catalog descriptions

The [Type description](../../cli/describe-object/type.md) exposes retained
live base-type properties such as category and storage. Support callback
names and other written base-type options can be present in analyzed
statements without being retained on the live catalog type
([#1463](https://github.com/kazuk/sql-fun/issues/1463)).
