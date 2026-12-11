# CREATE INDEX

## Overview

PostgreSQL index analysis binds the target relation and analyzes expression
keys and a partial-index predicate in that relation's scope. Plain key and
INCLUDE column names use the same scope. Supported targets are ordinary
tables, partitioned tables, and materialized views.
The resolved columns, key ordering, uniqueness and supported B-tree storage
settings are retained for later schema analysis, including
[ALTER INDEX](alter-index.md). An index name uses the target relation's schema.
IF NOT EXISTS follows the [shared relation-creation
policy](../statements.md).

```sql
CREATE UNIQUE INDEX items_label ON public.items (label) WITH (fillfactor = 90);
```

Expression keys and predicates use shared [expression](../expressions.md)
analysis. A partial-index predicate accepts boolean expressions and expressions
that PostgreSQL can implicitly convert to boolean. An unresolved column
prevents the definition from being added to the analysis catalog.
PostgreSQL checks effective immutability
when creating an index. sql-fun leaves that validation to PostgreSQL
([#1378](https://github.com/kazuk/sql-fun/issues/1378)). Retained keys can
inform supported INSERT conflict inference. See the
[INSERT catalog-service boundary](insert.md). Index construction, data
uniqueness checks and runtime access-method validation occur in PostgreSQL.

A string literal cast to `regclass` or `regprocedure` in an index key or
predicate can bind to a relation or an exact routine signature in the
analysis catalog. See [OID alias literals](../expressions/types-and-casts.md#oid-alias-literals)
for the supported forms. Index dependency registration for these references
is tracked in [#1508](https://github.com/kazuk/sql-fun/issues/1508).

Each key in a PostgreSQL `CREATE INDEX` depends on the class selected for its
access method. For example, `CREATE INDEX ix ON t (i public.c)` depends on
the B-tree class `public.c`. When the class is omitted, sql-fun records the
default class if the catalog identifies one for the key type and method.
An unresolved explicit class does not select the default. INCLUDE columns
do not select operator classes. Renaming an index preserves these dependencies.

A declaration on a partitioned parent records the index on that parent.
A declaration on a leaf table records a separate index on the leaf. Parent
declarations do not generate child index entries in the analysis catalog.
Index attachment relationships are tracked by
[#660](https://github.com/kazuk/sql-fun/issues/660).
An inline `CREATE TABLE ... PARTITION OF` currently lacks inherited column
analysis ([#546](https://github.com/kazuk/sql-fun/issues/546)). An index on a
column available only through that inheritance reports
[column_not_found_in_source](../../diagnostics/column_not_found_in_source.md).

## Dependencies

PostgreSQL index analysis records automatic dependencies on columns used by
ordinary index keys, INCLUDE entries, and predicates. An index with no plain key or
INCLUDE column also records an automatic dependency on the indexed relation.
Constraint-backed indexes retain their owning constraint relationship.
Bound expression references can also establish direct dependencies on other
catalog objects. A `regclass` literal that binds a sequence can contribute a
dependency. An OID alias literal such as `'public.t'::regclass` for a table
or `'public.f(int)'::regprocedure` for a function lacks that target binding
in index analysis ([#1522](https://github.com/kazuk/sql-fun/issues/1522)).
See [index descriptions](../../cli/describe-object.md#indexes) for how
registered relationships are reported.

## Dialect and engine-specific behavior

SQLite CREATE INDEX semantic analysis remains unimplemented
([#552](https://github.com/kazuk/sql-fun/issues/552)); receiving or
parsing such a statement is not equivalent support. PostgreSQL's supported
storage initialization is B-tree-specific. Sort USING expressions and other
missing index-analysis paths can fail before a retained index is produced.
Syntax options such as concurrency, tablespace and null-distinctness must not be
treated as executed or fully validated merely because they are retained in
syntax.

Index-element collations and operator-class compatibility with key types
are still incompletely validated. Concurrency, NULLS NOT DISTINCT and
tablespace properties also do not have complete analyzed application
([#547](https://github.com/kazuk/sql-fun/issues/547)). Expression-key scope,
partial predicates and supported B-tree storage settings are already analyzed;
the remaining modifier gap does not mean those implemented parts are absent.
PostgreSQL DROP INDEX is valid SQL. A schema input containing it can fail
initialization before the resulting catalog can be browsed
([#1386](https://github.com/kazuk/sql-fun/issues/1386)).
SQLite/Turso DROP INDEX and index maintenance are separately unimplemented in
the [statement support inventory](../statements.md#unimplemented-sqlite-and-turso-statement-analysis).

## Diagnostics

- [relation_not_found](../../diagnostics/relation_not_found.md): the target
  relation cannot be resolved.
- [index_invalid_create_target](../../diagnostics/index_invalid_create_target.md):
  the visible relation kind cannot be indexed.
- [conflicting_creation](../../diagnostics/conflicting_creation.md): the
  requested index identity conflicts with an existing relation.
- [index_invalid_alteration](../../diagnostics/index_invalid_alteration.md):
  shared B-tree storage-option validation rejects a checked option or value
  during initialization.

Expression diagnostics from keys and predicates retain their own codes.

A missing bare key or INCLUDE column reports
[column_not_found_in_source](../../diagnostics/column_not_found_in_source.md).
A predicate that cannot be implicitly converted to boolean reports
[query_predicate_type](../../diagnostics/query_predicate_type.md).
Prohibited index expressions and system-column references report
[index_invalid_expression](../../diagnostics/index_invalid_expression.md).

See [DROP INDEX](drop-index.md) for PostgreSQL index removal.
