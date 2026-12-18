# describe-object

Copy the resource ID from [list-object](list-object.md) and pass it unchanged.

```sh
sql-fun describe-object 'table:public.order%2Eitems'
```

The command uses the configured project datasource and schema dump.
Use the same datasource and schema options that you used to list the object.
For builtin objects, you can select `--schema-level builtin`.

Lookup uses the effective catalog for the selected context. Inherited objects
are accessible while visible. A local replacement takes precedence. A drop or
rename can hide the prior identity.

The description includes recorded creation and ALTER locations, attributes,
child definitions, and direct dependencies and dependents. The output
distinguishes known absence, information the catalog did not retain, and
partially retained collections. An existing object whose kind does not yet
have a description provider produces an explicit error. Description providers
are tracked in [#1065](https://github.com/kazuk/sql-fun/issues/1065).

## Schemas

Use `sql-fun list-object --kind schema` to find a PostgreSQL schema, including
an empty one. For example, if the list shows `schema:My%2ESchema` for
`"My.Schema"`, run `sql-fun describe-object 'schema:My%2ESchema'`.

Read `definition.attributes.value` for the name, the original
`if_not_exists` flag, the recorded owner and comment, ordered privilege
declarations
and extension membership. An omitted owner in the SQL can leave `owner`
null. The command does not guess the role that ran the statement.

`definition.children.value` lists statements embedded in `CREATE SCHEMA`
in declaration order. If a statement has no resolved definition, its
position is marked `unknown` and the list status is `partial`. For example,
`CREATE TABLE IF NOT EXISTS` can skip an existing table. An empty list
can also mean that all objects were
created separately. Use `sql-fun list-object --schema 'My.Schema'` to
browse current objects. Schema creation and alteration locations and
dependents are unavailable. Dependencies are partial when an extension
membership is recorded and otherwise unavailable.

## Foreign servers

For a PostgreSQL server named `"My.Server"`, copy the ID from
`sql-fun list-object --kind foreign-server` and run
`sql-fun describe-object 'foreign-server:My%2EServer'`. Server names are
database-wide. A dot inside the name stays encoded in the ID.

The `definition.attributes.status` field is always `partial`.
Read `definition.attributes.value.wrapper` for the resolved foreign data
wrapper name. The catalog does not retain server OPTIONS, TYPE, VERSION,
or CREATE and ALTER locations. Omitted options do not imply that the server
was declared without options. Servers have no child definitions. Direct
dependencies can link to the wrapper. User mappings are not reported as
dependent objects.

## Access methods

For PostgreSQL, copy the ID from `sql-fun list-object --kind access-method`
and pass it unchanged to `sql-fun describe-object 'access-method:My%2EAm'`.
Here the database-wide name is `"My.Am"`. The dot belongs to the name.
Use `sql-fun list-object --schema-level default --kind access-method` to
find methods declared in the PostgreSQL installation’s `schema.sql`.

Read `definition.attributes.value.kind` for `table` or `index` and
`definition.attributes.value.handler` for the declared handler name.
For example, `public."a.b"` appears as `["public", "a.b"]`. These components
do not identify a specific function overload, so the handler may have no
corresponding dependency reference. Creation and alteration locations are
not retained. Access methods have no child definitions.

## Foreign data wrappers

For a PostgreSQL wrapper named `"My.W"`, copy the ID from
`sql-fun list-object --kind foreign-data-wrapper` and run
`sql-fun describe-object 'foreign-data-wrapper:My%2EW'`. Wrapper names are
database-wide. The encoded dot belongs to the name.

In `definition.attributes.value`, a named handler preserves the identifiers
as written, while a named validator gives the resolved function name.
Each `components` array keeps quoted names containing dots in a single entry.
An omitted clause has kind `omitted`. An explicit `NO HANDLER` or
`NO VALIDATOR` has kind `explicit_none`. Options retain declaration order
and empty strings.

The catalog does not retain CREATE or ALTER locations for wrappers.
Direct references can include the validator and dependent foreign servers.
The handler name alone does not identify a function overload.

## Extensions

Use `sql-fun list-object --kind extension` to find an ID such as
`extension:My%2EExt` for PostgreSQL extension `"My.Ext"`. Extension names
are database-wide. Pass the ID unchanged, without adding a schema.

In `definition.attributes.value`, `schema` gives the effective installation
schema when known. A retained `declaration` shows the explicit `SCHEMA`
option and whether the statement used `IF NOT EXISTS`. An extension loaded
from a script can have a null `declaration`. Attributes are partial because
version and role ownership are unavailable.

Look for members in the direct relationship lists. A member can appear in
both lists when the catalog records membership and the reverse ownership
relationship. These lists can be incomplete. Creation and alteration
locations are unavailable.

## Functions

List the overloads and copy the complete `func:` ID for the one you want.
For example, given `public.overloaded(int4[])` returning `int4[]`, run

```sh
sql-fun list-object --kind function --name-prefix overloaded
sql-fun describe-object 'func:public.overloaded:1:I!pg_catalog.int4[]:pg_catalog.int4[]'
```

Read the parameters in child order, including OUT and TABLE columns.
Each parameter reports its mode, retained name and type, and whether a
default expression was recorded. For an anonymous row result, inspect the
output parameters for its fields.

Attributes include the result type and available function options. The
strictness, non-null result and set-returning flags describe what analysis
knows. A false flag does not establish an explicit SQL declaration.
Only ALTER statements with recorded parallel safety changes contribute
locations. Builtins may have no recorded source. Dependency lists cover
recorded direct relationships and can be incomplete.

## Procedures

Run `sql-fun list-object --kind procedure` and copy the full ID of the
overload you want. For example, for a procedure declared as `public.invoke()`:

```sh
sql-fun describe-object 'proc:public.invoke:0:!'
```

Read `definition.children.value` in declaration order for parameter names,
modes, types and default presence. The language, owner and privilege
declarations appear in `definition.attributes.value` when retained.
Use `list-object --kind language` to match a language dependency in the
selected layer. Languages do not yet have their own description provider.

## Aggregates

Run `sql-fun list-object --kind aggregate` and copy the complete
`aggregate:` ID into `sql-fun describe-object`. Keep the argument and
result types in the ID to select the same overload.

Read the arguments in child order. Attributes show the result type and
recorded parallel safety, owner and privilege declarations. For a schema
aggregate, inspect `support.value` for the state type, transition function,
optional final and combine functions, and sort operator. You can pass each
function ID to `describe-object`. The sort operator is a name only.

A null final function in a present support record means no final function
was recorded. For builtins, `support.status` can be `not_retained`, so you
cannot tell which functions were used. Attributes are partial because the
initial condition is unavailable. Source locations, ALTER history and direct
relationships have the same coverage limits as [functions](#functions).

## Ordinary views

For a `view:` resource ID, attributes include declared view options, CHECK
OPTION, retained ownership, attached rule and trigger resource references, and
recorded GRANT and REVOKE declarations. Rule and trigger references use the
resource IDs returned by `list-object`. Privilege declarations describe the
recorded statements. Effective permissions can also depend on role membership
and other grants.

The children list effective output columns in order, with resolved types and
expressions where available. A column with a standalone view default has a
`default` expression. The SELECT expression remains in `expression`.

The defining `query` is JSON. A `Simple` node contains its own ordered
`result_columns` and SELECT clauses. A `Set` node has `left` and `right` query
operands. A `Query` node holds the CTEs, its `body`, and trailing clauses.
A `Values` node holds the value rows. For example, the first projection
of the right operand of a top-level UNION is under
`children.value.query.Query.body.Set.right.Query.body.Simple.result_columns[0].expression`
when the UNION is represented inside a query boundary. Subqueries in expressions
use the same query representation. The representation reflects the definition
retained after analysis. Expression variants may evolve as SQL support expands.

For ordinary views, the description reports retained CREATE and applied ALTER
file paths and byte ranges. A view with no recorded alterations has an empty
ALTER list. If the catalog recorded only some locations for applied
alterations, the list is marked `partial`.

The catalog dependency lists can be partial. See
[operator relationships](https://github.com/kazuk/sql-fun/issues/1445).

Schema browsing currently initializes PostgreSQL schema contexts. SQLite
schema context initialization is tracked in [#1448][sqlite-initialization].

[sqlite-initialization]: https://github.com/kazuk/sql-fun/issues/1448

## Materialized views

Use `sql-fun list-object --kind materialized-view` to find the ID. For
example, to inspect the PostgreSQL materialized view `public."item.summary"`,
run `sql-fun describe-object 'materialized-view:public.item%2Esummary'`.

Read `definition.children.value.columns` in output order. Each column includes
its effective name, resolved type and defining expression where available.
The retained query is in `definition.children.value.query`, using the same
structure as [ordinary views](#ordinary-views).

The attributes include whether CREATE specified `IF NOT EXISTS`, the retained
owner, replica identity and recorded GRANT and REVOKE declarations. An explicit
`USING` clause supplies an `access_method.resource_id`. Without that clause,
`access_method` is null. The description cannot tell you whether the view is
currently populated or when it was last refreshed.

Use the CREATE and ALTER locations to find the defining statements. Check the
status of dependencies and dependents before relying on the lists. A
`partial` list shows only the relationships retained by schema analysis.

## Sequences

For a `sequence:` resource ID, the attributes include temporary status,
retained role ownership, and recorded privilege declarations. Attributes are
marked `partial` because the catalog does not retain the sequence's value type
and options. The description has no child definitions.

An `OWNED BY` association can appear as a partial dependency on the owning
table. The owning column is not currently retained. Source locations and
dependent objects are reported as `not_retained`. Progress is tracked in
[#545](https://github.com/kazuk/sql-fun/issues/545),
[#1451](https://github.com/kazuk/sql-fun/issues/1451), and
[#1452](https://github.com/kazuk/sql-fun/issues/1452).

## Types

For a `type:` resource ID, `definition.attributes.value.form` identifies the
retained definition form. The separate `category` field gives the
PostgreSQL type category code when available. A catalog entry can carry a
category without a full definition of that form.

Enum labels and composite fields appear in declaration order under
`definition.children`. Composite fields and domains include resolved type
references with declaration modifiers and explicit collations where retained.
A relation row type refers to its generating relation. Builtin and base types
include retained physical and storage properties where available. Ownership
and privilege declarations reflect the recorded catalog data. Base type
options are only partially retained. Domain constraint definitions and
builtin structural children are reported as `not_retained`. See
[CREATE TYPE](../sql-analysis/statements/create-type.md#catalog-descriptions)
and [CREATE DOMAIN](../sql-analysis/statements/create-domain.md#catalog-descriptions).

Creation can point to the generating statement of a relation row type. A
builtin loaded without originating SQL has an `absent` creation location.
Type creation and applied ALTER locations are otherwise limited by catalog
retention. Retained direct references appear as partial dependencies. General
reverse type dependencies are currently `not_retained`. Follow the work in
[#1462](https://github.com/kazuk/sql-fun/issues/1462),
[#1460](https://github.com/kazuk/sql-fun/issues/1460), and
[#1461](https://github.com/kazuk/sql-fun/issues/1461).

A builtin entry can include the recorded catalog name of its corresponding
array. An array catalog name is a SQL name and may have no separately listed
resource ID.

## Indexes

For an `index:` resource ID, attributes report the indexed relation,
uniqueness, deferrability, owning constraint, retained predicate, and effective
catalog settings. The relation uses the same resource ID as `list-object`.
Settings include the retained access method, typed storage overrides, and
statistics targets with their index column numbers. An empty settings
collection means no overrides are recorded for that category.

The children contain ordered `keys` and `includes` lists. Entries distinguish
column names supplied by a constraint, bound column references, and expression
keys. Predicates and expression keys use the retained structured expression
representation. Attributes and children are marked `partial` because some
modifiers, including tablespaces, key collations, and operator classes, are
outside the retained catalog definition. See
[CREATE INDEX](../sql-analysis/statements/create-index.md#dialect-and-engine-specific-behavior).

The creation location points to the statement that established the index.
For a constraint-generated index, this can be a CREATE TABLE or ALTER TABLE
statement. The owning constraint is reported independently.
An unavailable creation location is marked `not_retained`.
Adopting an existing index with ALTER TABLE ADD CONSTRAINT USING INDEX is
tracked in [#1520](https://github.com/kazuk/sql-fun/issues/1520).

The ALTER list gives the locations of applied ALTER INDEX statements in
application order, including renames. A complete history with no alterations
is an empty list. An incomplete history is marked `partial` when some locations
are available and `not_retained` when none are available.

The dependency list reports direct catalog registrations. An ordinary index
lists referenced columns by owning relation and column name. An index with no
plain key or INCLUDE column also lists its relation, even when expressions
reference columns. A constraint-backed index lists the owning constraint.
Reverse references include registered foreign keys that use the index.
A `partial` list shows the retained references, and
`not_retained` indicates that there are no reportable registrations.
Neither status establishes that all relationships are known.

SQLite CREATE INDEX analysis is tracked in
[#552](https://github.com/kazuk/sql-fun/issues/552). See the
[SQLite schema initialization issue][sqlite-initialization] for CLI availability.

## Operators

Copy the entire ID, including the encoded symbol and both operand slots.
For example, for a prefix `public.##` taking an integer, run

```sh
sql-fun list-object --kind operator
sql-fun describe-object 'operator:public.%23%23:!:pg_catalog.int4'
```

The `!` marks the missing operand. In the description, a null left operand
means prefix and a null right operand means postfix. Binary operators have
both operands. Check the result type and strictness for the selected overload.

Planner settings can include commutator and negator references, selectivity
estimators and hash or merge join flags. A null settings object or flag means
the information was unavailable. A false flag is a recorded value.
Operator source locations and ALTER history are unavailable. Direct dependency
lists can be incomplete and are unavailable for postfix operators.

## Operator families

Copy the entire PostgreSQL family ID, including the access method. Two
methods can have families with the same qualified name.

```sh
sql-fun list-object --schema-level builtin --kind operator-family
sql-fun describe-object --schema-level builtin 'operator-family:pg_catalog.integer_ops:btree'
```

The attributes give the qualified name and access method. Children include
strategy operators and support functions across all classes in the family,
including members added directly to the family. Each entry gives the member
name, slot number and left and right slot types. Ordering operators also
identify their ordering family. An empty list means the family has no members.

Creation and alteration locations are unavailable. Dependency lists can be
incomplete. SQLite has no operator families.

## Operator classes

PostgreSQL can use the same class name for different index access methods.
Keep the method suffix when copying the ID.

```sh
sql-fun list-object --schema-level builtin --kind operator-class
sql-fun describe-object --schema-level builtin 'operator-class:pg_catalog.int4_ops:btree'
```

The attributes include the qualified name, access method, family resource ID,
input type and default flag. A null `storage` means no separate storage type
was recorded.

Children list strategy operators and support functions owned by this class.
Each entry gives the member name, number and left and right slot types.
These types describe the slot and may differ from the function arguments.
An ordering operator can also specify an ordering family. Members shared by
the family or owned by another class are excluded. If ownership information
is incomplete, the list is marked `partial` or `not_retained`.

## Text search dictionaries

To find which template a PostgreSQL dictionary uses, copy its ID exactly
as listed, including any encoded punctuation.

```sh
sql-fun list-object --kind text-search-dictionary
sql-fun describe-object 'text-search-dictionary:public.My%2EWords'
```

The attributes have status `partial`. The `template` array contains the
resolved name components in order. For example, `["public", "My.Template"]`
identifies `public."My.Template"`. The `options` status is `not_retained`
even when the declaration supplied options. You cannot tell from this
output whether any options were set.

Use the template ID in dependencies to inspect the template itself.
Dependency and dependent lists can be incomplete. Dictionaries have no
child definitions. Creation locations and ALTER history are not retained.

## Text search templates

For a PostgreSQL template named `public."My.Template"`, copy the ID with the
encoded dot intact.

```sh
sql-fun list-object --kind text-search-template
sql-fun describe-object 'text-search-template:public.My%2ETemplate'
```

Under `definition.attributes.value`, `init` identifies the function that
initializes a dictionary and `lexize` identifies the function that converts
tokens to lexemes. Each resolved name is an array of identifier components.
If the template omits `INIT`, `init` is `null`.

Use dependencies to find the exact callback overloads and dependents to find
dictionaries using the template. These lists can be partial. Templates have
no child definitions. CREATE locations and ALTER history are not retained.

## Casts

Use `sql-fun list-object --kind cast` to find a PostgreSQL cast. Direction
matters. For example, `sql-fun describe-object 'cast:public.A%2EB:public.dest'`
describes the conversion from `public."A.B"` to `public.dest`.

Read `definition.attributes.value.source` and `target` for the type references.
The `context` indicates whether conversion is explicit, allowed on assignment,
or implicit. `preferred_implicit` marks a preferred implicit conversion.

When `method.status` is `present`, inspect `method.value.kind`:

- `binary` uses the same binary representation.
- `in_out` uses the source output and target input functions.
- `builtin_function` includes the recorded `signature`.
- `schema_function` includes the qualified `name` and ordered `arguments`
  identifying the overload.

A `not_retained` method leaves the mechanism unknown. Casts have no children.
Creation and ALTER locations are unavailable. SQLite CAST expressions do
not define catalog objects.

## Rules

PostgreSQL rule names are local to a table or view. Copy the entire ID from
`sql-fun list-object --kind rule`, including the parent. For example, to inspect
the rule `"skip:insert"` on `public.items`, run
`sql-fun describe-object 'rule:public.items:skip%3Ainsert'`.

In `definition.attributes.value`, follow `parent.resource_id` to the current
table or view. Read `name`, `event` and the effective `activation` mode
(`ordinary`, `disabled`, `replica` or `always`). The flag `replaces` records
`OR REPLACE` in the definition. The flag `instead` indicates whether the rule
substitutes its actions for the original operation.

`has_predicate` indicates a WHERE condition. The `actions` array lists statement
kinds in order. For DO NOTHING the array is empty. If analysis could not retain
a statement kind, its position contains `unknown` and the attributes status is
`partial`. These summaries omit SQL text. Rule ALTER history is not retained.

## Triggers

Copy the complete ID from `sql-fun list-object --kind trigger`. PostgreSQL
allows the same trigger name on different relations, so the ID includes
the owning table or view. For example, a trigger named `"log:id"` on
`public.entries` can be inspected with
`sql-fun describe-object 'trigger:public.entries:public.log%3Aid'`.
SQLite triggers are schema-scoped. Their IDs use `!` in the parent position.

The attributes show the trigger and target names as arrays of identifier
components, firing time, row or statement granularity, creation options and
whether a WHEN condition exists. PostgreSQL descriptions also include the
activation mode, function name and arguments, and applicable constraint
settings. ALTER locations are not retained.

The children list events and UPDATE OF columns in order. A SQLite column
that did not resolve has `resolved: false`. PostgreSQL transition aliases
identify old or new rows. SQLite bodies list command kinds in execution
order. These summaries omit the SQL text of conditions and commands.
