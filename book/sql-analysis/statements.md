# Top-level statements

Choose the statement you are writing or loading from a schema file. These pages
describe analysis support, not a promise that every subform accepted by the
SQL parser can be analyzed or executed.

- Queries: [SELECT](statements/select.md).
- Changes to rows: [INSERT](statements/insert.md), [UPDATE](statements/update.md),
  [DELETE](statements/delete.md), and [MERGE](statements/merge.md).
- Tables: [CREATE TABLE and CREATE TABLE AS](statements/create-table.md),
  [ALTER TABLE](statements/alter-table.md), and [DROP TABLE](statements/drop-table.md).
- Views: [CREATE VIEW](statements/create-view.md) and
  [ALTER VIEW](statements/alter-view.md).
- Indexes: [CREATE INDEX](statements/create-index.md),
  [ALTER INDEX](statements/alter-index.md), and [DROP INDEX](statements/drop-index.md).
- Write behavior: [CREATE/DROP RULE](statements/rules.md) and
  [CREATE/DROP TRIGGER](statements/triggers.md).
- Event triggers: [CREATE EVENT TRIGGER](statements/create-event-trigger.md),
  [ALTER EVENT TRIGGER and DROP EVENT TRIGGER](statements/alter-event-trigger.md).
- Types, routines, and operators: [CREATE TYPE](statements/create-type.md),
  [CREATE CAST](statements/create-cast.md),
  [DROP CAST](statements/create-cast.md#drop-cast),
  [CREATE DOMAIN](statements/create-domain.md),
  [CREATE FUNCTION](statements/create-function.md),
  [CREATE OPERATOR](statements/create-operator.md),
  [CREATE ACCESS METHOD](statements/create-access-method.md),
  [CREATE, ALTER and DROP TABLESPACE](statements/tablespaces.md),
  [CREATE OPERATOR CLASS](statements/create-operator-class.md), and
  [ALTER FUNCTION](statements/create-function.md#alter-function).
- Other schema statements: [sequences](statements/sequences.md),
  [CREATE and DROP COLLATION](statements/collation.md),
  [CREATE SCHEMA](statements/create-schema.md),
  [ALTER SCHEMA](statements/alter-schema.md),
  [DROP SCHEMA](statements/drop-schema.md),
  [ALTER ... OWNER TO](statements/alter-owner.md),
  [CREATE EXTENSION](statements/create-extension.md),
  [DROP EXTENSION](statements/drop-extension.md), [SET](statements/set.md),
  [COMMENT](statements/comment.md), and [DO](statements/do.md).

## Conflicting schema definitions

Schema analysis diagnoses duplicate definitions in supplied schema files,
including conflicts with earlier files. A rejected declaration preserves the
existing definition, and analysis continues with later statements.
Tables, views, sequences, and indexes share relation names in PostgreSQL;
standalone composite types also occupy that namespace. Other types and routine
overloads follow their own namespace rules. Names in different schemas remain
distinct.

Supported `IF NOT EXISTS` forms preserve existing definitions. PostgreSQL `OR
REPLACE` permits compatible view and routine replacements; it does not permit
replacing an unrelated object kind. SQLite table and view names are compared without
ASCII case distinctions, including quoted names. SQLite `CREATE INDEX` semantic
analysis and automatically generated database index names remain unsupported.
SQLite tables with repeated constraint names also remain unsupported by schema
analysis, although SQLite itself permits them.

In PostgreSQL, SQLite and Turso, [DROP TABLE](statements/drop-table.md)
removes the table definition and frees its name for a later CREATE TABLE.

The [conflicting_creation](../diagnostics/conflicting_creation.md) diagnostic
reports an object-identity conflict. Statement-specific existence diagnostics
and permitted no-op or replacement behavior are described on the statement
pages.

## PostgreSQL view removal

PostgreSQL schema analysis resolves `DROP VIEW` targets by qualification
and the search path. `IF EXISTS` skips missing targets. A visible table,
sequence, or materialized view under a requested name still causes an error.

`RESTRICT` is the default. It blocks the drop if a registered dependent view
or materialized view would remain. You can include dependent ordinary views
in the same `DROP VIEW` statement. `CASCADE` also removes transitively
dependent views and materialized views when those dependencies are registered.
Rules and triggers owned by a removed view disappear with it, as do indexes
on a removed materialized view. A rejected statement leaves every target
available. Subsequent statements see removed names as absent and can
recreate them.

An extension script can drop its own member views. A direct drop outside
that script is rejected while the extension still owns the view.

A column default on a surviving view or a declaration that uses the view's
row or array type can also block `RESTRICT`. `CASCADE` can remove a dependent
column from a surviving table and remove its dependent constraints, indexes,
and views. It also removes routine overloads whose signatures use the removed
view's row or array type. If a required removal is unsupported, schema analysis
rejects the cascade before changing the schema. Dependencies inside
SQL-standard routine bodies still need separate catalog support.
Further dependency coverage is tracked in
[#1197](https://github.com/kazuk/sql-fun/issues/1197).

PostgreSQL schema analysis also supports `DROP MATERIALIZED VIEW`.
Qualification and the search path determine which relation the name refers to.
`IF EXISTS` skips missing targets, and a visible ordinary view or table
still causes an error. The default `RESTRICT` permits dropping several
materialized views together when no dependent view would survive the
statement. `CASCADE` also removes transitively dependent views and
materialized views. Indexes attached to removed materialized views disappear
under either behavior. Rejected statements leave every target available.

The same dependency coverage limits apply to materialized view removal.
Analysis stops if a cascade requires removing an owning extension.
Commands requiring standalone SQL rendering report `query_deparse`.

For either drop command, a surviving view or rule that references the target
relation or one of its columns can block `RESTRICT`. `CASCADE` removes the
dependent view or ordinary rule.

## SQLite maintenance statements

`ANALYZE` and `VACUUM` produce no result columns. Bare `ANALYZE` represents a
statistics refresh across databases other than the temporary database. A named
target can identify a database, table, index, or view. SQLite accepts a view
target without gathering statistics for it. A schema-table target such as
`main.sqlite_schema` reloads stored statistics.

`VACUUM` uses `main` when the source database is omitted. `VACUUM INTO` takes a
scalar expression that must evaluate to a text filename. For example,
`VACUUM INTO 'copy.db'` uses a text literal. Analysis checks explicit operands
and provides a text type for a filename parameter. A conclusively missing
target or a statically non-text filename produces a diagnostic and analysis can
continue with following statements. The database engine evaluates
the destination and checks whether the file can be created. Analysis leaves the
logical schema available to following statements. Destination expressions use
the existing SQLite expression analyzer. For example, concatenation with
`||` is valid in SQLite and reaches the unfinished operator analyzer
([#504](https://github.com/kazuk/sql-fun/issues/504)).

In the current catalog, `ANALYZE`, `ANALYZE main`, `ANALYZE temp`, and
qualified targets backed by the catalog can be analyzed. Unqualified
`ANALYZE` names other than `main` and `temp`, as well as explicit database
names other than `main` and `temp` in either statement, reach the unfinished
attached-database lookup ([#550](https://github.com/kazuk/sql-fun/issues/550)).
A qualified `ANALYZE` target can reach the unfinished index lookup when the
catalog cannot establish that it is an existing table, view, or index
([#552](https://github.com/kazuk/sql-fun/issues/552)). These lookup gaps can
terminate analysis.

SQLite connections with legacy double-quoted strings enabled can accept a
double-quoted filename literal. sql-fun treats it as an identifier. Use single
quotes for filename literals
([#1343](https://github.com/kazuk/sql-fun/issues/1343)). Turso-specific runtime
behavior is unverified.

### Index maintenance

`REINDEX` represents rebuilding all eligible indexes. A qualified name selects
a table or index in the named database. In SQLite an unqualified collation
name takes precedence over a table or index of the same name. SQLite 3.53 and
later also recognize unqualified `EXPRESSIONS`, which selects expression
indexes in addition to any matching named targets.

`OPTIMIZE INDEX [name]` is available for a datasource whose engine is
`Turso` and whose SQL dialect is SQLite. With no name it targets all eligible
indexes. A named ordinary B-tree index is accepted with no optimization
effect. Turso requires its experimental index-method feature to execute
`OPTIMIZE INDEX` and disallows `REINDEX` in MVCC mode. These are runtime
prerequisites. SQLite's `PRAGMA optimize` is a separate statement.

Both maintenance statements produce no result columns and preserve logical
index definitions. Named analysis can reach unfinished production catalog
lookups for [attached database names](https://github.com/kazuk/sql-fun/issues/550),
[index identities and methods](https://github.com/kazuk/sql-fun/issues/552),
or [registered collations and Turso locale index usage](https://github.com/kazuk/sql-fun/issues/1345).
These lookup gaps can terminate analysis. Turso execution behavior was checked
against the Turso 0.8.3 source and upstream tests without a live runtime.

## SQLite and Turso view removal

`DROP VIEW [IF EXISTS] [database-name.]view-name` resolves the visible
relation by name. An unqualified name searches the temporary schema before
the main database and attached databases. A qualified name selects only its
named database. A successful drop removes the view from the catalog used to
analyze subsequent statements. Base tables and dependent views keep their
definitions. SQLite also removes triggers on the dropped view.

SQLite accepts `IF EXISTS` for a missing view or an unknown database and
reports a wrong-kind error for a table. Turso accepts `IF EXISTS` for a
missing view or a table, and reports an error for an unknown database even
with `IF EXISTS`. Turso v0.8.3 keeps trigger definitions on view removal.

Resolution of an attached database qualifier requires catalog information
that the production analyzer does not yet supply
([#550](https://github.com/kazuk/sql-fun/issues/550)).

## Unimplemented SQLite and Turso statement analysis

The following SQLite/Turso statements are recognized but cannot yet be analyzed
or used to change the schema known to subsequent analysis. Using them can
terminate analysis instead of producing a structured diagnostic.

| Statement family | Missing analysis | Tracking issue |
| --- | --- | --- |
| Attached databases | ATTACH and DETACH | [#550](https://github.com/kazuk/sql-fun/issues/550) |
| Transactions | BEGIN, COMMIT, ROLLBACK, SAVEPOINT and RELEASE | [#551](https://github.com/kazuk/sql-fun/issues/551) |
| Index lifecycle | CREATE INDEX and DROP INDEX | [#552](https://github.com/kazuk/sql-fun/issues/552) |
| Virtual tables | CREATE VIRTUAL TABLE | [#554](https://github.com/kazuk/sql-fun/issues/554) |
| Connection settings | PRAGMA statements | [#557](https://github.com/kazuk/sql-fun/issues/557) |
| Materialized views | CREATE MATERIALIZED VIEW | [#558](https://github.com/kazuk/sql-fun/issues/558) |
| Named types | CREATE TYPE and DROP TYPE | [#559](https://github.com/kazuk/sql-fun/issues/559) |
| Sequences | CREATE SEQUENCE and DROP SEQUENCE | [#560](https://github.com/kazuk/sql-fun/issues/560) |
| Domains | CREATE DOMAIN and DROP DOMAIN | [#561](https://github.com/kazuk/sql-fun/issues/561) |

This inventory includes recognized Turso
extensions; it does not assert that every form is legal in stock SQLite.
PostgreSQL support for a similarly named statement does not implement these
SQLite/Turso operations. In particular, an explicit PRAGMA cannot currently
establish connection state for later analysis. Rename propagation has the
additional [PRAGMA-state limitation](statements/alter-table.md#rename-table).

## Other PostgreSQL utility statements

SQL analysis checks PostgreSQL `GRANT` and `REVOKE` declarations in schema
and extension scripts. It resolves catalog objects, routine signatures, columns
and named roles. Schema-wide declarations apply to matching objects present
when the statement is analyzed. The catalog retains declarations in order,
including grant options and membership options. Analysis does not compute
effective permissions or execute cascading revocations. SQL rendering is
tracked separately.

Schema-wide table declarations do not currently reach foreign tables
([#2107](https://github.com/kazuk/sql-fun/issues/2107)).

Schema-wide routine declarations do not currently reach builtin PostgreSQL
routines such as `pg_catalog.abs(integer)`. This limitation is tracked in
[#2101](https://github.com/kazuk/sql-fun/issues/2101).

For `GRANT` and `REVOKE` on PostgreSQL large objects, SQL analysis checks
privileges, roles, and options and records the declarations in order by
database-local OID. A valid OID can be used on its first occurrence, including
values above the signed 32-bit range. The search path does not affect OID
identity. Analysis does not verify that a large object exists, infer its
owner or initial privileges, or track creation and deletion through functions
such as `lo_create` and `lo_unlink`.

The shipped catalogs lack privilege targets for configuration parameters,
databases, foreign-data wrappers and servers, procedural languages, and
tablespaces. Schema privileges require a retained schema definition. A
declaration targeting a missing definition produces a diagnostic. See
[#1178](https://github.com/kazuk/sql-fun/issues/1178).

PostgreSQL `CREATE FOREIGN DATA WRAPPER` is analyzed in project schema
and extension scripts. Wrapper names are database-wide. sql-fun retains both
`HANDLER` and `VALIDATOR` as opaque identifiers, preserving their written
qualification and quoted identifier boundaries. Offline analysis does not
look up these callbacks or validate their PostgreSQL ABI, existence, or
signatures. The `NO HANDLER` and `NO VALIDATOR` clauses leave the corresponding
callback unset.

Duplicate wrapper names, repeated routine clauses, and duplicate options
produce [`foreign_data_wrapper_invalid_definition`][fdw-diagnostic]. A
definition that passes these checks becomes visible to subsequent statements
in the analysis catalog, including ownership changes and privilege
declarations. PostgreSQL checks the creator's superuser status and runs any
specified validator at execution time. Offline analysis retains option values
and leaves their runtime acceptance to PostgreSQL.

Direct `analyze` and `test` inputs support this statement. Rendered SQL
preserves the routine clauses, including explicit `NO` clauses, and the
option names and values.

A direct `DROP FOREIGN DATA WRAPPER` currently fails during statement analysis
and does not remove the wrapper from the analysis catalog. See
[#2044](https://github.com/kazuk/sql-fun/issues/2044).

PostgreSQL [`DROP PROCEDURE`](statements/create-function.md#drop-procedure)
removes selected overloads from subsequent analysis. A rejected target or
dependency check leaves the entire list unchanged.

PostgreSQL `DROP FUNCTION` removes the selected overload from subsequent
schema and extension analysis. Supply the input argument types to select one
overload, or omit the signature when the name identifies a unique function.
`IF EXISTS` skips a missing target. An ambiguous name still produces a
diagnostic.

Foreign-data wrapper callbacks are opaque to analysis. Dropping a function or
an extension that provides one does not match the callback reference or
propagate `RESTRICT` or `CASCADE` through it. A callback reference alone
does not remove the wrapper or its servers.

The default `RESTRICT` rejects removal when a view, materialized view, or
index has a recorded dependency on the function overload. `CASCADE` removes
those dependents, including views that query removed views or reference
their composite row types. Other dependents, such as triggers and rules,
remain tracked in
[#1185](https://github.com/kazuk/sql-fun/issues/1185).

PostgreSQL `ALTER EXTENSION ... ADD` and `ALTER EXTENSION ... DROP` resolve
existing objects in the analysis catalog. Supply the extension through the
configured extension loader or register its name with `CREATE EXTENSION`.
Configured scripts establish membership for supported objects created during
installation and updates. Routine signatures use exact input types. An omitted
signature requires a unique visible match.

ADD requires an object without an extension membership. DROP requires the
object to belong to the named extension and leaves its definition available.
Subsequent statements see the revised membership.

Use `ALTER EXTENSION ... ADD SCHEMA` to attach an existing schema other
than the extension’s installation schema. Attaching a schema leaves its
contents under their current ownership. Use `ALTER EXTENSION ... DROP SCHEMA`
to detach it while preserving the schema and its contents. See
[DROP EXTENSION](statements/drop-extension.md) for removal behavior.

For `TRANSFORM FOR type LANGUAGE language`, declare the transform before
changing its membership. Equivalent type names such as `integer` and
`pg_catalog.int4` identify the same type. The language name must match exactly
after PostgreSQL identifier folding.

`CREATE TRANSFORM` accepts a FROM SQL function, a TO SQL function, or both.
sql-fun checks the target type and language. It keeps each conversion
function name and argument type list without looking them up. This allows
references such as `pg_catalog.varchar_support(internal)` even when the
offline catalog omits the function. PostgreSQL checks that the functions
exist and have eligible signatures and volatility when you run the statement.

`CREATE OR REPLACE TRANSFORM` replaces both directions, so omitting a
direction removes it. Removing extension membership leaves the transform
and its functions available.
Dropping the owning extension removes its transforms. See
[DROP EXTENSION](statements/drop-extension.md) for how to keep a transform.

Analysis stops on foreign tables
and array types whose PostgreSQL catalog identities
are unavailable
([#1189](https://github.com/kazuk/sql-fun/issues/1189)).
`sql-fun test` can analyze standalone membership statements against the
configured catalog and report membership diagnostics for supported targets.

Procedural-language membership uses the exact database-wide name.
See [CREATE LANGUAGE](statements/create-language.md) and
[DROP EXTENSION](statements/drop-extension.md) for detachment and removal behavior.

Event trigger membership uses the exact database-wide name. Detaching an event
trigger preserves its definition. Removing the owning extension also removes
the event trigger, including when a table drop cascades through an
extension-owned sequence. See [CREATE EVENT TRIGGER](statements/create-event-trigger.md),
  [ALTER EVENT TRIGGER and DROP EVENT TRIGGER](statements/alter-event-trigger.md).

Foreign-data wrappers and foreign servers use exact database-wide names in
separate namespaces. Detaching either object from its extension preserves the
server's dependency on its wrapper. Dropping an extension that owns a
server removes the server and preserves its wrapper if the wrapper is
unaffected by the drop. To keep the server, detach it with
`ALTER EXTENSION ... DROP SERVER` before dropping the extension.
When an extension owns a wrapper,
`DROP EXTENSION ... RESTRICT` rejects removal if a server outside the extension
uses the wrapper. `CASCADE` removes dependent servers and also removes their
owning extensions when they belong to other extensions. Subsequent statements
can reuse the removed names.

External user mappings on an extension-owned server block
`DROP EXTENSION ... RESTRICT`. With `CASCADE`, removing a server also
removes its mappings, including when the server is removed through its
foreign-data wrapper. Dropping the last mapping releases that dependency.

Foreign tables depending on a removed server block `RESTRICT`.
`CASCADE` removes these tables and their row types. A foreign table created by an
extension script or attached with `ALTER EXTENSION ... ADD FOREIGN TABLE`
is removed with its extension. Its server survives unless separately removed.
Use `ALTER EXTENSION ... DROP FOREIGN TABLE` to detach the table while keeping
its row type and server dependency. If a server cascade reaches a foreign
table that still belongs to another extension, it removes that extension too.

Analysis retains the `HANDLER` name without resolving it to a
function, so dropping that function cannot trigger wrapper removal through
this reference. Analysis resolves the `VALIDATOR` function and tracks its
dependency, but direct `DROP FUNCTION` analysis does not yet follow it
([#1185](https://github.com/kazuk/sql-fun/issues/1185)).

See [PostgreSQL view removal](#postgresql-view-removal) for `DROP VIEW` behavior.

`ALTER DEFAULT PRIVILEGES` and `CREATE FOREIGN TABLE` support syntax recognition
and SQL text generation, including PostgreSQL 18's `ON LARGE OBJECTS` and
foreign-table `LIKE` forms. With an explicitly configured PostgreSQL 17 target,
those two new forms report
[incompatible_engine_version](../diagnostics/incompatible_engine_version.md).
Recognizing the syntax does not establish that SQL analysis is complete.

`ALTER DEFAULT PRIVILEGES` does not yet resolve named roles and schemas,
validate privileges and grantees, or change the analysis catalog
([#955](https://github.com/kazuk/sql-fun/issues/955)). Analysis of engine-compatible
forms can still terminate without a structured semantic diagnostic.

Declare the wrapper and server in the supplied schema before the foreign table.

```sql
CREATE FOREIGN DATA WRAPPER remote_wrapper;
CREATE SERVER inventory FOREIGN DATA WRAPPER remote_wrapper;
CREATE FOREIGN TABLE products (id integer NOT NULL, title text)
  SERVER inventory OPTIONS (table_name 'catalog');
SELECT * FROM products;
```

Analysis resolves the server, column types and inherited columns and makes
the table and its row type available to subsequent statements.
`IF NOT EXISTS` preserves an existing relation. From PostgreSQL 18,
`LIKE` expands columns at the position of each clause. Use
`INCLUDING DEFAULTS`, `INCLUDING GENERATED` and `INCLUDING CONSTRAINTS`
to copy defaults, generation expressions and checks. Copying does not create
local indexes or identity sequences. A copied generation expression such as
`id + 1` refers to the destination table’s copy of `id`.

PostgreSQL allows a foreign table to repeat an inherited `CHECK` with the same
name and expression. sql-fun rejects this declaration and leaves the foreign
table unavailable to later queries ([#1928](https://github.com/kazuk/sql-fun/issues/1928)).

Analysis checks for duplicate options within each list. It does not run
wrapper-specific validators, connect to the server or discover remote columns.
See [query_analysis](../diagnostics/query_analysis.md).

`DROP FOREIGN TABLE` currently terminates schema analysis instead of removing
the foreign table ([#2103](https://github.com/kazuk/sql-fun/issues/2103)).

`CREATE FOREIGN TABLE ... PARTITION OF` is valid PostgreSQL syntax.
It can terminate analysis before the partition is registered
([#1645](https://github.com/kazuk/sql-fun/issues/1645)).

Standalone PostgreSQL `NOTIFY` retains its channel and optional payload during
syntax conversion, but semantic analysis is unimplemented and can terminate
analysis ([#1098](https://github.com/kazuk/sql-fun/issues/1098)). Notification
delivery and SQL rendering are not supported. For NOTIFY within a rule, see
[CREATE RULE](statements/rules.md).

## PostgreSQL CREATE SERVER

sql-fun analyzes PostgreSQL `CREATE SERVER` in standalone SQL and schema
scripts. The named foreign-data wrapper must already be declared in the
analysis catalog, for example by a selected extension. A successful schema
declaration makes the server available to subsequent schema statements,
including ownership changes and privilege declarations.

Server names are database-wide. If the server already exists,
`IF NOT EXISTS` preserves its definition and skips checking the requested
wrapper and options. An unguarded duplicate name, a missing wrapper for a new
server, or repeated option names produce
[`invalid_foreign_server`](../diagnostics/invalid_foreign_server.md).

`TYPE`, `VERSION`, and `OPTIONS` are accepted. PostgreSQL checks runtime
privileges and extension-specific options. Offline analysis does not access
server-side files or connect to a remote server.

## PostgreSQL user mappings

`CREATE USER MAPPING` registers one mapping per local principal and foreign
server. Declare the server and any named role first. `IF NOT EXISTS` keeps
an existing mapping and skips option checks. A new mapping must specify
each option name only once. `DROP USER MAPPING` removes that pair only. With
`IF EXISTS`, a missing role, server or mapping leaves the catalog unchanged.
Other lookup failures and duplicate declarations produce
[`invalid_user_mapping`](../diagnostics/invalid_user_mapping.md).

For user mappings, `PUBLIC` and `"public"` both specify the mapping for all
users. A mixed-case quoted name such as `"Public"` refers to a specific role.

Offline analysis treats `USER` and `CURRENT_USER` as the same principal
and keeps `SESSION_USER` separate. At execution time these may refer to
the same role as each other or a named role. Duplicate detection and
`DROP` matching can therefore differ from PostgreSQL. Remote credentials
in `OPTIONS` do not identify the local principal. PostgreSQL checks
wrapper-specific options.

## PostgreSQL text search templates

`DROP TEXT SEARCH TEMPLATE` currently terminates schema analysis
([#2102](https://github.com/kazuk/sql-fun/issues/2102)).

Schema analysis registers valid `CREATE TEXT SEARCH TEMPLATE` declarations
from project schemas and extension scripts. An unqualified template is
created in the first existing schema in the active search path. An
unqualified callback is resolved through the active routine search path.

In schema dumps used by the server, qualify templates with the schema
alone, for example `public.words`. The shared catalog is independent of
the datasource's `database-name`, so a declaration using `mydb.public.words`
can report `unknown database mydb` even when the datasource names `mydb`.

`LEXIZE` is required and takes four `internal` arguments. Optional `INIT`
takes one `internal` argument. Both callbacks must return `internal`, and
their input signatures must match exactly. The options may appear in
either order. If an option is repeated, every occurrence must resolve and
the last binding is used.

SQL analysis resolves callback identities without executing the routines.
You can use builtin callbacks such as `pg_catalog.dsimple_init` and
`pg_catalog.dsimple_lexize` in a new template. A declaration that reuses a
builtin template name in the same schema, such as `pg_catalog.simple`,
reports a duplicate.

Use `ALTER EXTENSION ... ADD TEXT SEARCH TEMPLATE` to attach an existing
template to an extension. `ALTER EXTENSION ... DROP TEXT SEARCH TEMPLATE`
detaches it and preserves the template, its callbacks, and the dictionaries
that use it. See [DROP EXTENSION](statements/drop-extension.md) for the effects
of dropping the owning extension.

Query SQL rendering for template declarations is unsupported.

## PostgreSQL text search parsers

`DROP TEXT SEARCH PARSER` currently terminates schema analysis
([#2102](https://github.com/kazuk/sql-fun/issues/2102)).

Schema analysis registers valid `CREATE TEXT SEARCH PARSER` declarations from
project schemas and extension scripts. An unqualified declaration uses the
first existing schema in the active search path. Unqualified callback names
and parser membership targets use the active search path, excluding temporary
schemas. A qualified name selects the named schema.

| Option | Exact argument types | Result type |
| --- | --- | --- |
| `START` | `internal, integer` | `internal` |
| `GETTOKEN` | `internal, internal, internal` | `internal` |
| `END` | `internal` | `void` |
| `LEXTYPES` | `internal` | `internal` |
| `HEADLINE` (optional) | `internal, internal, tsquery` | `internal` |

The bundled PostgreSQL catalogs do not currently include standard parser
callbacks such as `pg_catalog.prsd_start`, so declarations using them are
rejected ([#2108](https://github.com/kazuk/sql-fun/issues/2108)).

Every occurrence of a repeated option must resolve with the required signature.
The last occurrence supplies the callback. Analysis resolves callbacks from
their declarations without executing them. A rejected declaration leaves the
catalog unchanged and reports
[invalid_text_search_parser](../diagnostics/invalid_text_search_parser.md).

`ALTER EXTENSION ... ADD TEXT SEARCH PARSER` attaches an existing parser.
`ALTER EXTENSION ... DROP TEXT SEARCH PARSER` detaches it while preserving
its definition and callback dependencies. See
[DROP EXTENSION](statements/drop-extension.md) for removal behavior.

The shipped catalog omits builtin parser definitions and callbacks such as
`pg_catalog.prsd_start`. These objects are unavailable to lookup in the
shipped catalog ([#1541](https://github.com/kazuk/sql-fun/issues/1541)).
`DROP FUNCTION` analysis does not yet check parser dependents
([#1185](https://github.com/kazuk/sql-fun/issues/1185)).
Query SQL rendering for parser declarations is unsupported.

## PostgreSQL text search configurations

`DROP TEXT SEARCH CONFIGURATION` currently terminates schema analysis
([#2102](https://github.com/kazuk/sql-fun/issues/2102)).

Schema analysis registers configurations declared in builtin, extension and
project SQL. For example, a project can copy a bundled configuration and
attach the new configuration to an installed extension.

```sql
CREATE TEXT SEARCH CONFIGURATION public.custom (COPY = pg_catalog.english);
ALTER EXTENSION my_extension ADD TEXT SEARCH CONFIGURATION public.custom;
```

You can repeat `COPY` or repeat `PARSER` within a declaration. The last
value takes effect. Every `COPY` source must exist. Mixing the two options
is invalid. The copy remains available if
the source is later removed. With `PARSER`, analysis checks identifier syntax
only. It does not verify parser existence or track parser dependencies.
Analysis does not evaluate full-text function arguments or reproduce text
search execution.

Schema scripts can use `ALTER TEXT SEARCH CONFIGURATION` to edit mappings.
Token aliases follow SQL identifier quoting and case rules. Analysis does
not check whether a parser recognizes an alias. Dictionary names must
resolve when the statement is analyzed.

- `ADD MAPPING` records an ordered dictionary list for each token. An
  existing mapping rejects the statement.
- `ALTER MAPPING FOR ... WITH` sets the list even for an unmapped token.
- `ALTER MAPPING ... REPLACE ... WITH` replaces every occurrence in the
  selected lists, or in all lists when `FOR` is omitted.
- `DROP MAPPING` removes the selected mappings. An absent mapping
  rejects the statement unless you specify `IF EXISTS`.

A configuration created with `PARSER` starts empty. `COPY` takes an
independent snapshot of the source mappings. A token without a registered
mapping is unmapped, including in a copy of a builtin configuration.
An error on any token leaves all mappings unchanged.

Query SQL rendering for configuration declarations and mapping changes
is unsupported.

## PostgreSQL text search dictionaries

`DROP TEXT SEARCH DICTIONARY` currently terminates schema analysis
([#2102](https://github.com/kazuk/sql-fun/issues/2102)).

Schema analysis registers valid `CREATE TEXT SEARCH DICTIONARY` declarations
from project schemas and extension scripts. An unqualified dictionary is
created in the first existing schema in the active search path. An
unqualified `TEMPLATE` reference is resolved through the active search path,
excluding the temporary schema. A qualified reference selects the named
schema. Every `TEMPLATE` occurrence must resolve, and the last occurrence
selects the template. Dictionary names must be unique within their schema.

A template without `INIT` rejects dictionary options. For a template with
`INIT`, PostgreSQL checks the remaining options when it runs that callback.
Offline analysis records the dictionary and its template without running the
callback or checking files it may load.

You can use builtin templates such as `pg_catalog.simple` in dictionary
declarations. Builtin dictionaries and initial configuration mappings are
available for analysis, including when you copy a builtin configuration.
Membership statements can resolve dictionaries declared
by analyzed schemas or extension scripts. See
[#1189](https://github.com/kazuk/sql-fun/issues/1189) for catalog lookup coverage.

Use `ALTER EXTENSION ... ADD TEXT SEARCH DICTIONARY` to attach an existing
dictionary in the analysis catalog, or
`ALTER EXTENSION ... DROP TEXT SEARCH DICTIONARY` to detach it
while keeping its definition and template. A successful cascade that removes the
owning extension also removes the dictionary from subsequent schema analysis.
Other dictionaries using the same template remain available unless the cascade
also reaches them. A configuration depends on each
dictionary in its mappings until its last use is removed. Removing
a dictionary through an extension cascade also removes dependent
configurations, including copies that still use it. Failed mapping declarations
create no dictionary dependencies.

Query SQL rendering for dictionary declarations is unsupported.

## PostgreSQL procedural language declarations

The SQL parser recognizes `CREATE LANGUAGE` with a `HANDLER` clause,
including `CREATE TRUSTED LANGUAGE` and declarations with an inline handler
or validator. Schema loading stops when it reaches the declaration because
language registration is pending
([#1246](https://github.com/kazuk/sql-fun/issues/1246)).
Commands that render the declaration as SQL report `query_deparse`.

[fdw-diagnostic]: ../diagnostics/foreign_data_wrapper_invalid_definition.md
