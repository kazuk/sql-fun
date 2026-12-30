# CREATE TRIGGER / DROP TRIGGER

## Overview

PostgreSQL and SQLite `CREATE TRIGGER` analysis checks the target, event
columns, timing, row/statement granularity, WHEN expression, and applicable
constraint and transition-table options. PostgreSQL function references have a
verified zero-input signature returning `trigger`; arguments written in `EXECUTE
FUNCTION (...)` are treated as strings, not SQL input expressions. The analyzer
does not execute or inspect the function body. SQLite command bodies are
analyzed as SELECT/INSERT/UPDATE/DELETE statements in written order, including
references to available OLD/NEW columns in nested expressions.

A valid trigger definition becomes available for subsequent schema analysis.
PostgreSQL trigger names belong to the owning relation; SQLite trigger names
belong to a schema and are compared without case sensitivity. A TEMP
SQLite trigger is registered in `temp`, even when its target is in `main`. `IF
NOT EXISTS` preserves the existing definition; PostgreSQL `OR REPLACE` replaces
an eligible existing definition.

When you rename a SQLite column, sql-fun updates references to it in the
`WHEN` condition and body of triggers attached to other tables or views.
In this example, renaming `t.a` to `c` changes the assignment to
`SET c = NEW.id`. The trigger stays attached to `events`.

```sql
CREATE TABLE t(a, b);
CREATE TABLE events(id);
CREATE TRIGGER audit AFTER INSERT ON events
BEGIN
  UPDATE t SET a = NEW.id;
END;
ALTER TABLE t RENAME a TO c;
```

SQLite accepts unknown `UPDATE OF` column names. Analysis determines a column's
type only when it exists in the target relation. Trigger expressions and SQLite
body commands share the existing expression/DML support limits.

PostgreSQL row triggers can refer to whole rows in `WHEN` conditions.
An INSERT trigger can test `NEW`, a DELETE trigger can test `OLD`, and an
UPDATE trigger can reference both. Statement triggers have neither row.
For example, `WHEN (NEW IS NOT NULL)` is supported. PostgreSQL also accepts
`WHEN (OLD IS DISTINCT FROM NEW)` on UPDATE, but analysis currently fails to
resolve equality for the two named rows
([#804](https://github.com/kazuk/sql-fun/issues/804)).

An invalid trigger definition does not become available to subsequent schema
analysis. PostgreSQL `DROP TRIGGER` resolves the ON relation and its trigger
name within that relation. `IF EXISTS` accepts a missing trigger or relation
without changing the schema. After a successful drop, the trigger is no longer
available to subsequent statements in the same schema analysis.

Named types referenced in a PostgreSQL trigger's `WHEN` expression can
prevent a type drop under `RESTRICT`. Replacing or dropping the trigger
updates those dependencies. Dropping the owning table or view through
`DROP TABLE` or `DROP VIEW` removes its triggers even under `RESTRICT`.
A later type drop is then free of those trigger dependencies.

Creating a row trigger on a partitioned table does not add it to existing
partitions in analysis. Dropping a parent trigger can also leave its partition
clones in the analyzed catalog ([#2113](https://github.com/kazuk/sql-fun/issues/2113)).

`DROP FUNCTION` can currently leave dependent triggers in the analyzed schema
([#1185](https://github.com/kazuk/sql-fun/issues/1185)). A view removed by
`DROP FUNCTION ... CASCADE` or `DROP OPERATOR ... CASCADE` can leave its
triggers' type dependencies behind ([#1513](https://github.com/kazuk/sql-fun/pull/1513)).

SQLite `DROP TRIGGER` uses the schema-scoped trigger namespace, comparing ASCII
identifiers without case sensitivity. An unqualified name searches TEMP, main,
and the explicitly configured attached-schema order. Configure attached schemas
in their SQLite ATTACH order: the earliest attached database wins when names
collide across attachments. A qualified name selects that schema only. The
resolved trigger supplies its owning relation; no ON relation or dependency
behavior is invented. `IF EXISTS` retains an explicit no-op when lookup finds no
definition. After a successful drop, the trigger is no longer available to
subsequent statements in the same schema analysis.

The CLI can load PostgreSQL trigger definitions from the project schema.
To check a definition and get its rendered SQL, pass the `CREATE TRIGGER`
statement directly to `analyze` with the target and trigger function available
in the selected schema.

For PostgreSQL tables, [ALTER TABLE](alter-table.md#postgresql-trigger-and-rule-activation)
can change a trigger's activation mode. Creating or replacing a trigger sets
ordinary activation.

## Dialect and engine-specific behavior

PostgreSQL trigger functions and SQLite trigger bodies are different analysis
paths, as described above. Registering or dropping a definition updates only the
effective analysis catalog; it never installs or removes a database trigger. See
[CREATE VIEW](create-view.md#writable-views) for the separate evaluation of
view-write capabilities.

### SQLite RAISE

Use `RAISE(IGNORE)` or `RAISE(ROLLBACK, message)`, `RAISE(ABORT, message)`,
and `RAISE(FAIL, message)` in a SQLite trigger's WHEN expression or command
body. A message can be a SQL expression, including references to the OLD and
NEW columns available for the event. SQLite 3.47.0 and later support expression
messages. Valid SQLite messages such as `'invalid id: ' || NEW.id` and
`printf('invalid id: %d', NEW.id)` still encounter the existing gaps in
[operator analysis](https://github.com/kazuk/sql-fun/issues/504) and
[scalar function analysis](https://github.com/kazuk/sql-fun/issues/505),
respectively.

When SQLite evaluates a RAISE expression, it applies the corresponding
[trigger action](https://www.sqlite.org/lang_createtrigger.html#the_raise_function)
without producing a scalar value.

## Diagnostics

- [query_invalid_raise_placement](../../diagnostics/query_invalid_raise_placement.md):
  RAISE appears outside a SQLite trigger program.
- [trigger_invalid_definition](../../diagnostics/trigger_invalid_definition.md):
  a checked target, duplicate identity, timing/event/option combination,
  event-column binding, WHEN condition, trigger function or drop requirement is
  invalid.

SQLite body statements and supported WHEN expressions can emit their shared
statement and expression diagnostics. Unknown SQLite UPDATE OF names are
not automatically invalid trigger definitions.

The [identifier length lint](../../diagnostics/long_identifier.md) checks the
name assigned by PostgreSQL `CREATE TRIGGER` when enabled.
