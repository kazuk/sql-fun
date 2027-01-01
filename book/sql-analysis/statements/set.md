# SET

## Overview

For ordinary PostgreSQL settings, sql-fun resolves a single supplied
expression and records the variable name/value in the analysis context.

```sql
SET statement_timeout = 0;
```

This is retained configuration metadata. It does not configure a live session,
discover project metadata, or implicitly select an engine/datasource. Select the
analysis environment through the explicit [configuration
inputs](../../installation.md).

## Dialect and engine-specific behavior

PostgreSQL project schemas can contain search path assignments such as

```sql
SET search_path TO public, callbacks, pg_catalog;
```

sql-fun records the ordered arguments, including quoted names and empty
strings. It also recognizes `SET LOCAL`, `SET SESSION`, `DEFAULT` and
`FROM CURRENT`. A standalone `RESET search_path;` is recorded as a reset.
It does not expand `"$user"` or simulate session settings.
These statements leave the search path used for subsequent schema statements
and application queries unchanged. Configure the analysis search path through
the datasource independently of the session that produced the dump.

During PostgreSQL extension installation and updates, top-level
`SET search_path` assignments with explicit schema names affect where later
statements create and look up unqualified objects. Each script starts with
its own installation search path. Application queries continue to use the
datasource search path.

`RESET search_path` is recorded in extension scripts and leaves the active
analysis path in effect. A subsequent unqualified reference or declaration can
therefore use a different schema than PostgreSQL would use after the reset
([#2118](https://github.com/kazuk/sql-fun/issues/2118)). `SET LOCAL`,
`DEFAULT`, `FROM CURRENT` and assignments containing `"$user"` are also
recorded without applying a path change.

Other settings still require one expression. General RESET, DEFAULT,
FROM CURRENT, transaction options and multiargument forms may be parsed
without completing analysis.
Recording a setting is not evidence
that all effects on PostgreSQL semantics are modeled. SQLite PRAGMA and
attachment changes are separate analysis boundaries; in particular
rename-related PRAGMA behavior remains unmodeled.

SQLite/Turso PRAGMA, ATTACH and DETACH analysis remains unimplemented; see the
[statement support
inventory](../statements.md#unimplemented-sqlite-and-turso-statement-analysis).
These paths do not acquire PostgreSQL semantics from similarly named commands.

## Diagnostics

The single-expression path can emit the shared expression/name/type diagnostics.
It does not define a setting-specific diagnostic code or validate the complete
PostgreSQL setting catalog. Unsupported argument shapes can fail analysis rather
than emitting a new structured setting diagnostic.
