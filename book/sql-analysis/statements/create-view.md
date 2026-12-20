# CREATE VIEW

A PostgreSQL view introduces a composite row type.

## Overview

View analysis checks the defining SELECT and reports its ordered result columns.
An explicit column-name list renames outputs by position; too many names or
duplicate output names are rejected. The query uses the shared
[SELECT](select.md), [clauses](../clauses.md) and
[expressions](../expressions.md) rules. Catalog application publishes an
applicable definition for later statements. A compatible PostgreSQL OR REPLACE
preserves retained relation state and owner; an incompatible result-column
replacement leaves the prior definition intact.

```sql
CREATE VIEW public.item_names AS SELECT id, label FROM public.items;
```

### Writable views

Ordinary view writes are analyzed from the schema declarations you explicitly
load. PostgreSQL supports automatic writes through a single eligible relation,
matching INSTEAD OF triggers, and unconditional INSTEAD rules. INSERT and UPDATE
are independent: an INSERT trigger does not permit UPDATE. SQLite requires a
matching INSTEAD OF trigger; an UPDATE OF trigger requires at least one of its
listed columns in SET. Materialized views remain read-only.

Automatic views retain direct-column aliases through nested views. DISTINCT,
GROUP BY, HAVING, window functions, set-returning projections, joins, set
operations, WITH, LIMIT and OFFSET prevent automatic writes. Computed columns
cannot be assigned, even with DEFAULT, but remain available in RETURNING.
Assignable columns retain effective base defaults plus generated and identity
restrictions; ALTER VIEW column defaults override base defaults. PostgreSQL
expands view UPDATE DEFAULT before checking base generated/ALWAYS identity
columns. These assignments are rejected through automatic views even though
the corresponding table UPDATE DEFAULT and view INSERT DEFAULT are allowed.
Trigger/rule NEW-row fields have their own assignment semantics.

RETURNING is checked independently. An applicable INSTEAD rule requires an
unconditional replacement action with RETURNING. Conditional INSTEAD rules block
automatic writes; an INSTEAD OF trigger can still permit the operation.
Additional DO ALSO rules can coexist with automatic writes. For automatic
PostgreSQL views, ON CONFLICT inference maps aliases to real underlying
arbiters. Trigger-backed views allow targetless DO NOTHING without exposing base
indexes. Rule replacement and trigger paths with INSERT/UPDATE rules reject ON
CONFLICT. SQLite views reject UPSERT. Modifier and partial-index inference
has the same [INSERT conflict-target limitations](insert.md#overview).

Load trigger and rule declarations, replacements, drops, and view defaults
after the
view declaration, in schema order. Invalid view declarations produce structured
semantic diagnostics and leave the existing definition intact. If a catalog
reports `view_missing_write_metadata`, rebuild it from complete schema
declarations before analyzing writes. Analysis does not execute trigger
functions, rule actions, CHECK OPTION checks, or runtime row constraints.
Generating SQL text for trigger and rule declarations from analysis results is not
currently supported. Broader rule and ALTER VIEW processing remains tracked
separately.

## Dialect and engine-specific behavior

PostgreSQL and SQLite both have CREATE VIEW analysis, with the different write
mechanisms described above. SQLite relation names use ASCII case-insensitive
lookup. Materialized views remain read-only; PostgreSQL materialized-query
definitions are handled through the table-as path described at [CREATE
TABLE](create-table.md#create-table-as). Analysis does not enforce runtime CHECK
OPTION checks or execute the defining query.

For view removal, see [SQLite and Turso DROP VIEW](../statements.md#sqlite-and-turso-view-removal).
SQLite/Turso CREATE MATERIALIZED VIEW analysis remains unimplemented. See the
[statement support inventory](../statements.md#unimplemented-sqlite-and-turso-statement-analysis).

A named PostgreSQL type used in a view query expression can block
`DROP TYPE ... RESTRICT` even when the type is absent from the view's output
columns. For example, a cast inside an `IS NULL` projection can create such a
dependency. See [PostgreSQL view removal](../statements.md#postgresql-view-removal)
for relation dependency coverage.

Schema dependency queries include exact PostgreSQL operator overloads used by
ordinary operator calls in view and materialized view queries, and in view
column defaults. They include resolved built-in overloads, even when
PostgreSQL omits their physical dependency records. See
[ORDER BY](../clauses/order-by.md) and
[membership predicates](../expressions/operators-and-predicates.md#membership)
for remaining dependency coverage limits.

## Diagnostics

- [conflicting_creation](../../diagnostics/conflicting_creation.md): creation or
  replacement conflicts with an existing identity or incompatible output shape.
- [view_invalid_target](../../diagnostics/view_invalid_target.md): a checked
  view-write target is invalid.
- [view_missing_write_metadata](../../diagnostics/view_missing_write_metadata.md):
  effective semantic definitions needed to evaluate a write are unavailable.

Query diagnostics come from the shared SELECT/clause/expression paths. A write
through the view can also emit its INSERT or UPDATE diagnostic; declaration
success alone does not prove writability.
