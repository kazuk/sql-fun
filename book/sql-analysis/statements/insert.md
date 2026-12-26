# INSERT

## Overview

PostgreSQL and SQLite INSERT analysis checks destination columns and the
VALUES or query source, conflict policy, and RETURNING result names, types, and
nullability. Without RETURNING, the analyzed statement has no result columns.
DEFAULT VALUES and PostgreSQL per-value DEFAULT remain distinct from explicit
expressions; analysis does not evaluate database defaults or execute the INSERT.

Explicit destination columns follow the supplied order. PostgreSQL also permits
values for only the first columns when the column list is omitted; SQLite
requires values for every non-generated column in that form. Generated and
PostgreSQL identity columns are checked against DEFAULT and OVERRIDING rules.
PostgreSQL assignment conversions constrain INSERT inputs, including inputs from
SELECT sources. SQLite inputs retain SQLite's dynamic typing rather than using
PostgreSQL assignment casts; successful analysis does not guarantee that a value
passes runtime constraints, including STRICT table checks.

RETURNING resolves destination columns and expands `*`. PostgreSQL permits
`alias.*` and hides the original table name after an INSERT alias is supplied.
SQLite RETURNING uses the original table name and rejects qualified stars.
PostgreSQL INSERT CTEs expose their RETURNING columns to subsequent queries; a
CTE without RETURNING cannot be read as a relation. SQLite permits WITH before
INSERT but does not permit INSERT inside a CTE body.

DO NOTHING checks conflict targets against catalog constraints and
unique indexes, including matching expression keys and identical partial-index
predicates. Named constraint targets require constraint names retained in the
schema; automatically generated database names are not inferred.

PostgreSQL allows a named immediate exclusion constraint with DO NOTHING.
Analysis currently rejects this target. See
[#581](https://github.com/kazuk/sql-fun/issues/581) for conflict targets and
[#1024](https://github.com/kazuk/sql-fun/issues/1024) for DO UPDATE.

Explicit conflict collations and operator classes are looked up by name, using
qualification, the search path, database encoding and index access method where
applicable. SQLite conflict collation names are compared without case
sensitivity; BINARY, NOCASE and RTRIM are known, while custom names require
explicit declaration. This does not install a runtime collation.

Matching conflict targets with collation/operator-class modifiers, and
determining whether a general partial-index predicate is implied by the conflict
predicate, remain incomplete and can terminate analysis. Their implementation
and production INSERT end-to-end verification remain tracked in
[#581](https://github.com/kazuk/sql-fun/issues/581). Successful
collation/operator-class lookup alone does not establish those INSERT
capabilities. DO UPDATE remains explicitly unimplemented
([#1024](https://github.com/kazuk/sql-fun/issues/1024)); it does not produce a
successful INSERT analysis, including later actions in SQLite UPSERT chains.

View-target eligibility and defaults are described once in [CREATE
VIEW](create-view.md#writable-views). Shared [WITH](../clauses/with.md),
[RETURNING](../clauses/returning.md), [type
conversions](../expressions/types-and-casts.md) and [parameter
inference](../expressions/parameters.md) apply to the supported sources and
outputs.

## Dialect and engine-specific behavior

Both PostgreSQL and SQLite have dedicated INSERT analysis. Their destination
widths, assignment rules and RETURNING scopes differ as described above. The
SQLite parser and expression limitations in the [reference
overview](../../sql-analysis.md) still apply. PostgreSQL 18 destination row
images remain a separate unimplemented boundary
([#621](https://github.com/kazuk/sql-fun/issues/621)); grammar recognition is
not support for binding them. Native SQLite analyzer support is not a claim that
the server initialization API supports SQLite.

Multi-row VALUES sources inherit the
[first-row output-metadata limitation](select.md#values-result-metadata)
([#565](https://github.com/kazuk/sql-fun/issues/565)).

## Diagnostics

- [relation_not_found](../../diagnostics/relation_not_found.md): the requested
  destination cannot be resolved.
- [column_not_found_in_table](../../diagnostics/column_not_found_in_table.md):
  an explicit destination column does not exist.
- [insert_semantics](../../diagnostics/insert_semantics.md): a checked
  destination/source width, duplicate target, generated or identity assignment,
  assignment conversion, view-write, RETURNING or conflict-arbiter rule fails.
- [view_missing_write_metadata](../../diagnostics/view_missing_write_metadata.md):
  the selected view lacks the effective semantic metadata required to evaluate
  writability.

Shared expression and name-resolution findings are described at their owning
[expression pages](../expressions.md). A parser or analyzer failure is distinct
from a structured semantic diagnostic.
