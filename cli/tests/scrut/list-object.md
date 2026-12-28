# Browse the current project schema

The bare command discovers the project and lists the dump's definitions across
kinds. The effective tablespace inventory includes the builtin tablespaces.
The builtin integer type appears only when listing the builtin layer.

```scrut
$ project="$SQL_FUN_API_FIXTURE/list-project"
> mkdir "$project"
> sed 's/database.products/database.default/' \
>   "$SQL_FUN_API_FIXTURE/Cargo.toml" > "$project/Cargo.toml"
> printf 'CREATE SCHEMA empty; CREATE TABLE public.entries(id int4);\n' > "$project/sqlfun.develop.sql"
> cd "$project"
> unset SQL_FUN_DATASOURCE SQL_FUN_SCHEMA SQL_FUN_SCHEMA_FILE
> export SQL_FUN_HOME="$SQL_FUN_API_FIXTURE/home"
> "$SQL_FUN_BIN" list-object | cut -f2
schema:empty
tablespace:pg_default
tablespace:pg_global
table:public.entries
type:public.entries
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> resource_id=$("$SQL_FUN_BIN" list-object --kind schema --json | jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -c '[.resource_id, .definition.attributes.value.name, .definition.children.status]'
["schema:empty","empty","absent"]
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> "$SQL_FUN_BIN" list-object --kind table --kind table --kind type \
>   --schema public --name-prefix ent --name-contains tri --json |
> jq -r '.[].resource_id'
table:public.entries
type:public.entries
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> "$SQL_FUN_BIN" list-object --schema-level builtin --kind type --json |
> jq -r '.[].resource_id'
type:pg_catalog.int4
type:pg_catalog.internal
type:pg_catalog.trigger
type:pg_catalog.void
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> "$SQL_FUN_BIN" list-object --name-prefix Entries --json
[]
```

## List unqualified language names

```scrut
$ mkdir "$SQL_FUN_API_FIXTURE/language-list-project"
> cd "$SQL_FUN_API_FIXTURE/language-list-project"
> cp ../list-project/Cargo.toml .
> cat > sqlfun.develop.sql <<'SQL'
> CREATE TYPE pg_catalog.language_handler AS ENUM ('stub');
> CREATE FUNCTION public.handler() RETURNS pg_catalog.language_handler
>   LANGUAGE c AS 'handler';
> CREATE LANGUAGE "my.lang" HANDLER public.handler;
> CREATE OR REPLACE LANGUAGE "my.lang" HANDLER public.handler;
> SQL
> "$SQL_FUN_BIN" list-object --kind language --name-prefix my --json | jq -r '.[].resource_id'
language:my%2Elang
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/language-list-project"
> "$SQL_FUN_BIN" list-object --kind language --schema public --json
[]
```

## Browse text search parsers after extension changes

The project dump progresses through three catalog states. The filter returns
the exact qualified resource IDs for the parsers visible in each state.

```scrut
$ project="$SQL_FUN_API_FIXTURE/parser-list-project"
> mkdir "$project"
> sed 's/database.products/database.default/' \
>   "$SQL_FUN_API_FIXTURE/Cargo.toml" > "$project/Cargo.toml"
> cat > "$project/sqlfun.develop.sql" <<'SQL'
> CREATE FUNCTION public.parser_start(internal, int4)
>   RETURNS internal AS 'prsd_start' LANGUAGE internal;
> CREATE FUNCTION public.parser_token(internal, internal, internal)
>   RETURNS internal AS 'prsd_nexttoken' LANGUAGE internal;
> CREATE FUNCTION public.parser_end(internal)
>   RETURNS void AS 'prsd_end' LANGUAGE internal;
> CREATE FUNCTION public.parser_types(internal)
>   RETURNS internal AS 'prsd_lextype' LANGUAGE internal;
> CREATE SCHEMA other;
> CREATE TEXT SEARCH PARSER other.example
>   (START = parser_start, GETTOKEN = parser_token,
>    END = parser_end, LEXTYPES = parser_types);
> CREATE TEXT SEARCH PARSER public.example
>   (START = parser_start, GETTOKEN = parser_token,
>    END = parser_end, LEXTYPES = parser_types);
> CREATE EXTENSION parsers;
> ALTER EXTENSION parsers ADD TEXT SEARCH PARSER public.example;
> SQL
> cd "$project"
> unset SQL_FUN_DATASOURCE SQL_FUN_SCHEMA SQL_FUN_SCHEMA_FILE
> export SQL_FUN_HOME="$SQL_FUN_API_FIXTURE/home"
> set -o pipefail
> "$SQL_FUN_BIN" list-object --kind text-search-parser --json | jq -r '.[].resource_id'
text-search-parser:other.example
text-search-parser:public.example
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/parser-list-project"
> printf '%s\n' 'DROP EXTENSION parsers RESTRICT;' >> sqlfun.develop.sql
> "$SQL_FUN_BIN" list-object --kind text-search-parser --json | jq -r '.[].resource_id'
text-search-parser:other.example
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/parser-list-project"
> cat >> sqlfun.develop.sql <<'SQL'
> CREATE TEXT SEARCH PARSER public.example
>   (START = parser_start, GETTOKEN = parser_token,
>    END = parser_end, LEXTYPES = parser_types);
> SQL
> "$SQL_FUN_BIN" list-object --kind text-search-parser --schema public --json |
>   jq -r '.[].resource_id'
text-search-parser:public.example
```

## Describe a listed table

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> resource_id=$("$SQL_FUN_BIN" list-object --kind table --json |
>   jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind,
>     .definition.children.value.columns[0].sql_type.resource_id'
table:public.entries
Table
type:pg_catalog.int4
```

## Describe a missing identity

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> "$SQL_FUN_BIN" describe-object table:public.missing 2>&1
Error: JsonRpcError { code: -32054, message: resource not found, data: null }
[1]
```

## Describe a listed view

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' \
>   'CREATE VIEW public."entry.ids" (entry_id, spare_id) AS' \
>   'SELECT id, id FROM (SELECT id FROM public.entries) AS derived;' \
>   'ALTER VIEW public."entry.ids" ALTER COLUMN entry_id SET DEFAULT 4;' \
>   'ALTER VIEW public."entry.ids" ALTER COLUMN spare_id SET DEFAULT 5;' \
>   'ALTER VIEW public."entry.ids" ALTER COLUMN spare_id DROP DEFAULT;' \
>   >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind view --json |
>   jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind,
>     (.definition.children.value.columns[0] | .name, .default.Const.Integer),
>     (.definition.children.value.columns[1] | has("default")),
>     (.definition.children.value.query.Query.body.Simple |
>      .from_clause[0].SubQuery.select_statement.Query.body.Simple |
>      .result_columns[0].expression | type)'
view:public.entry%2Eids
View
entry_id
4
false
object
```

## Describe a listed sequence

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' \
>   'CREATE SEQUENCE public."entry:id" OWNED BY public.entries.id;' \
>   >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind sequence --json |
>   jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind, .definition.attributes.status,
>     .dependencies.value[0].resource_id'
sequence:public.entry%3Aid
Sequence
partial
table:public.entries
```

## Describe a listed type

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE TYPE public."Entry.State" AS ENUM' \
>   "('open', 'closed');" \
>   >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind type --json |
>   jq -r '.[] | select(.resource_id == "type:public.Entry%2EState") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind, .definition.attributes.value.category,
>     .definition.children.value.labels[]'
type:public.Entry%2EState
Type
E
open
closed
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> resource_id=$("$SQL_FUN_BIN" list-object --kind type --json |
>   jq -r '.[] | select(.resource_id == "type:public.Entry%2EState") | .resource_id')
> jq -n --arg id "$resource_id" '{schema_snapshots:[
>   {name:"enum-order",resource_id:$id,path:"$.definition.children.value.labels",expected:["open","closed"]}
> ]}' > type-snapshots.json
> "$SQL_FUN_BIN" test type-snapshots.json --junit-xml type-snapshots.xml
PASS enum-order
1 cases: 1 passed, 0 failed or errored
```

## Describe listed indexes with equal local names

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' \
>   'CREATE SCHEMA index_sample;' \
>   'CREATE TABLE index_sample.entries(id int4, extra int4);' \
>   'CREATE UNIQUE INDEX "entry.keys" ON index_sample.entries' \
>   '  (COALESCE(id, 0), id DESC, (CAST(id AS int4)))' \
>   '  INCLUDE (extra) WITH (fillfactor = 80)' \
>   '  WHERE id IS NOT NULL;' \
>   'CREATE FUNCTION public.entry_index_key(int4) RETURNS int4' \
>   "  LANGUAGE sql IMMUTABLE AS 'SELECT \$1';" \
>   'CREATE INDEX entry_expression ON public.entries' \
>   '  (public.entry_index_key(id));' \
>   'ALTER INDEX index_sample."entry.keys"' \
>   '  ALTER COLUMN 1 SET STATISTICS 12;' \
>   'CREATE INDEX "entry.keys" ON public.entries(id);' \
>   'CREATE INDEX old_index ON public.entries(id);' \
>   'ALTER INDEX public.old_index RENAME TO renamed_index;' \
>   >> sqlfun.develop.sql
> for schema in index_sample public; do
>   resource_id=$("$SQL_FUN_BIN" list-object --kind index \
>     --schema "$schema" --json |
>     jq -r '.[] | select(.qualified_name | contains("entry.keys")) | .resource_id')
>   "$SQL_FUN_BIN" describe-object "$resource_id" |
>     jq -c '[.resource_id, .definition.kind, .creation.status, .alterations.status,
>       (.definition.attributes.value | .relation.value.resource_id,
>         .unique, (.predicate | (. // {}) | keys[0]), .settings.storage_parameters.fillfactor,
>         .settings.statistics_targets[0]),
>       (.definition.children.value |
>         [.keys[] | (.element | keys[0]), .order], (.includes | length),
>         (.keys[2].element.Expression.TypeCast.target_type |
>           (. // {}) | keys[0])),
>       .dependencies.status,
>       [.dependencies.value[] | [.kind, (.resource_id // .owner_resource_id), .name]]]'
> done
["index:index_sample.entry%2Ekeys","Index","present","present","table:index_sample.entries",true,"NullTest",{"Integer":80},{"column":1,"target":12},["Expression","Asc","BoundColumn","Desc","Expression","Asc"],1,"Concrete","partial",[["object","operator-class:pg_catalog.int4_ops:btree",null],["column","table:index_sample.entries","id"],["column","table:index_sample.entries","extra"],["object","tablespace:pg_default",null]]]
["index:public.entry%2Ekeys","Index","present","present","table:public.entries",false,null,null,null,["BoundColumn","Asc"],0,null,"partial",[["object","operator-class:pg_catalog.int4_ops:btree",null],["column","table:public.entries","id"],["object","tablespace:pg_default",null]]]
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> "$SQL_FUN_BIN" describe-object index:public.old_index 2>&1
Error: JsonRpcError { code: -32054, message: resource not found, data: null }
[1]
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> function_id=$("$SQL_FUN_BIN" list-object --kind function \
>   --name-prefix entry_index_key --json | jq -r '.[0].resource_id')
> index_id=$("$SQL_FUN_BIN" list-object --kind index \
>   --name-prefix entry_expression --json | jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$index_id" |
>   jq -r --arg function_id "$function_id" '
>     .dependencies.value |
>     any(.resource_id == $function_id),
>     any(.resource_id == "table:public.entries"),
>     any(.kind == "column" and .name == "id")'
> "$SQL_FUN_BIN" describe-object "$function_id" |
>   jq -r --arg index_id "$index_id" '
>     .definition.kind, .definition.children.value[0].mode,
>     .definition.attributes.value.volatility,
>     (.dependents.value | any(.resource_id == $index_id))'
true
true
true
Function
In
Immutable
true
```

## Describe a constraint-owned index

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE TABLE public.owned_entries (id int4,' \
>   'CONSTRAINT owned_key UNIQUE (id) DEFERRABLE);' \
>   'CREATE UNIQUE INDEX supporting_index' \
>   '  ON public.entries(id);' \
>   'CREATE TABLE public.referencing_entries (entry_id int4,' \
>   'CONSTRAINT entry_fk FOREIGN KEY (entry_id)' \
>   '  REFERENCES public.entries(id));' \
>   >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind index \
>   --name-prefix owned_key --json |
>   jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.attributes.value.deferrable,
>     (.definition.attributes.value.owning_constraint | .kind, .name),
>     .definition.children.value.keys[0].element.ColumnName'
index:public.owned_key
true
constraint
owned_key
id
```

## Index locations identify the statements that establish and alter the index

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' \
>   'CREATE TABLE public.index_origins (id int4, other int4,' \
>   '  CONSTRAINT index_origin_create UNIQUE (id));' \
>   'ALTER TABLE public.index_origins' \
>   '  ADD CONSTRAINT index_origin_alter UNIQUE (other);' \
>   'CREATE INDEX index_origin_explicit ON public.index_origins(id);' \
>   'ALTER INDEX public.index_origin_explicit SET (fillfactor = 80);' \
>   'ALTER INDEX public.index_origin_explicit RENAME TO index_origin_renamed;' \
>   >> sqlfun.develop.sql
> for name in create alter renamed; do
>   resource_id=$("$SQL_FUN_BIN" list-object --kind index \
>     --name-prefix "index_origin_$name" --json | jq -r '.[0].resource_id')
>   "$SQL_FUN_BIN" describe-object "$resource_id" |
>     jq -r --rawfile sql sqlfun.develop.sql '
>       def statement:
>         (.path | endswith("/sqlfun.develop.sql")),
>         ($sql[.start:.end] | sub("^[[:space:]]+"; "") |
>           sub(";?[[:space:]]*$"; ""));
>       .creation.status, (.creation.value | statement), .alterations.status,
>       (.alterations.value | length), (.alterations.value[] | statement)'
> done
present
true
CREATE TABLE public.index_origins (id int4, other int4,
  CONSTRAINT index_origin_create UNIQUE (id))
present
0
present
true
ALTER TABLE public.index_origins
  ADD CONSTRAINT index_origin_alter UNIQUE (other)
present
0
present
true
CREATE INDEX index_origin_explicit ON public.index_origins(id)
present
2
true
ALTER INDEX public.index_origin_explicit SET (fillfactor = 80)
true
ALTER INDEX public.index_origin_explicit RENAME TO index_origin_renamed
```

## Describe a registered dependent of an index

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> resource_id=$("$SQL_FUN_BIN" list-object --kind index \
>   --name-prefix supporting_index --json |
>   jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.dependents.status,
>     (.dependents.value[] | .owner_resource_id, .name)'
partial
table:public.referencing_entries
entry_fk
```

## Follow the bound relation after a rename and name reuse

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE TABLE public.original_target (id int4);' \
>   'CREATE INDEX bound_target ON public.original_target (id);' \
>   'ALTER TABLE public.original_target RENAME TO renamed_target;' \
>   'CREATE TABLE public.original_target (id int4);' \
>   'CREATE MATERIALIZED VIEW public.indexed_view AS' \
>   'SELECT id FROM public.renamed_target;' \
>   'CREATE INDEX bound_view ON public.indexed_view (id);' \
>   >> sqlfun.develop.sql
> "$SQL_FUN_BIN" list-object --kind index --name-prefix bound_ --json |
>   jq -r '.[].resource_id' |
>   while IFS= read -r resource_id; do
>     "$SQL_FUN_BIN" describe-object "$resource_id" |
>       jq -r '.resource_id,
>         .definition.attributes.value.relation.value.resource_id,
>         (.dependencies.value[] |
>           .kind, (.resource_id // .owner_resource_id), .name)'
>   done
index:public.bound_target
table:public.renamed_target
object
operator-class:pg_catalog.int4_ops:btree
null
column
table:public.renamed_target
id
object
tablespace:pg_default
null
index:public.bound_view
materialized-view:public.indexed_view
object
operator-class:pg_catalog.int4_ops:btree
null
column
materialized-view:public.indexed_view
id
object
tablespace:pg_default
null
```

## Describe a listed materialized view

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> resource_id=$("$SQL_FUN_BIN" list-object --kind materialized-view \
>   --name-prefix indexed_view --json |
>   jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind,
>     .definition.attributes.value.replica_identity.mode,
>     .definition.children.value.columns[0].name,
>     (.definition.children.value.query | type)'
materialized-view:public.indexed_view
MaterializedView
default
id
object
```

## Inspect a quoted aggregate and its transition function

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> cat > sqlfun.develop.sql <<'SQL'
> CREATE FUNCTION public.step(int4, int4) RETURNS int4 LANGUAGE SQL AS 'SELECT $1';
> CREATE AGGREGATE public."sum:items"(int4)
>   (SFUNC = public.step, STYPE = int4, PARALLEL = SAFE);
> SQL
> function_id=$("$SQL_FUN_BIN" list-object --kind function --json | jq -er '.[0].resource_id')
> aggregate_id=$("$SQL_FUN_BIN" list-object --kind aggregate --json | jq -er '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$aggregate_id" |
>   jq -r --arg function_id "$function_id" '
>     .creation.status, .definition.kind, .definition.children.value[0].mode,
>     (.definition.attributes.value |
>       .parallel_safety, .support.status,
>       (.support.value.transition == $function_id),
>       .support.value.state_type.resource_id, .support.value.final_function)'
present
Aggregate
In
Safe
present
true
type:pg_catalog.int4
null
```

## Inspect a procedure after replacing its language

```scrut
$ cd "$SQL_FUN_API_FIXTURE/language-list-project"
> cat >> sqlfun.develop.sql <<'SQL'
> CREATE LANGUAGE old_lang HANDLER public.handler;
> CREATE PROCEDURE public.invoke(INOUT x int4) LANGUAGE old_lang AS 'body';
> CREATE OR REPLACE PROCEDURE public.invoke(INOUT x int4)
>   LANGUAGE "my.lang" AS 'body';
> SQL
> lang=$("$SQL_FUN_BIN" list-object --kind language --name-prefix my --json |
>   jq -er '.[0].resource_id')
> id=$("$SQL_FUN_BIN" list-object --kind procedure --json |
>   jq -er '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$id" | jq -r --arg lang "$lang" '
>   .definition.kind, .definition.children.value[0].mode,
>   ([.dependencies.value[].resource_id
>     | select(startswith("language:"))] == [$lang])'
Procedure
InOut
true
```

## Inspect the listed prefix operator

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> cat > sqlfun.develop.sql <<'SQL'
> CREATE FUNCTION public.same(int4) RETURNS int4 LANGUAGE SQL AS 'SELECT $1';
> CREATE OPERATOR public.## (RIGHTARG = int4, FUNCTION = public.same);
> SQL
> id=$("$SQL_FUN_BIN" list-object --kind operator --json | jq -er '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$id" | jq -r --arg id "$id" '
>   (.resource_id == $id), .definition.kind,
>   (.definition.attributes.value | .left, .right.resource_id, .result_type.resource_id)'
true
Operator
null
type:pg_catalog.int4
type:pg_catalog.int4
```

## Describe a listed extension

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' \
>   'CREATE EXTENSION IF NOT EXISTS "My.Ext" WITH SCHEMA public;' \
>   >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind extension --json |
>   jq -r '.[] | select(.resource_id == "extension:My%2EExt") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -cr '.resource_id, .definition.kind,
>     .definition.attributes.value.schema, .definition.attributes.value.declaration'
extension:My%2EExt
Extension
public
{}
```

## Describe a listed foreign data wrapper

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE FOREIGN DATA WRAPPER "My.W" NO VALIDATOR;' >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind foreign-data-wrapper --json |
>   jq -r '.[] | select(.resource_id == "foreign-data-wrapper:My%2EW") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind, .definition.attributes.value.validator.kind'
foreign-data-wrapper:My%2EW
ForeignDataWrapper
absent
```

## Describe a listed foreign server

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE FOREIGN DATA WRAPPER bridge;' \
>   'CREATE SERVER "My.Server" FOREIGN DATA WRAPPER bridge;' >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind foreign-server --json |
>   jq -r '.[] | select(.resource_id == "foreign-server:My%2EServer") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -r '.resource_id, .definition.kind, .definition.attributes.status,
>     .definition.attributes.value.wrapper'
foreign-server:My%2EServer
ForeignServer
partial
bridge
```

## Describe a listed access method

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE ACCESS METHOD "My.Am" TYPE TABLE
>   HANDLER public."a.b";' >> sqlfun.develop.sql
> resource_id=$("$SQL_FUN_BIN" list-object --kind access-method --json |
>   jq -r '.[] | select(.resource_id == "access-method:My%2EAm") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -c '[.resource_id, (.definition.attributes.value | .kind, .handler)]'
["access-method:My%2EAm","table",["public","a.b"]]
```

## Describe a listed text search template and dictionary

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> cat >> sqlfun.develop.sql <<'SQL'
> CREATE FUNCTION public.normalize(internal, internal, internal, internal)
>   RETURNS internal AS 'fixture' LANGUAGE C;
> CREATE TEXT SEARCH TEMPLATE public."My.Template" (LEXIZE = public.normalize);
> CREATE TEXT SEARCH DICTIONARY public."My.Words" (TEMPLATE = public."My.Template");
> SQL
> resource_id=$("$SQL_FUN_BIN" list-object --kind text-search-template --json |
>   jq -r '.[] | select(.resource_id ==
>     "text-search-template:public.My%2ETemplate") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$resource_id" |
>   jq -c '[.resource_id, (.definition.attributes.value | .init, .lexize)]'
> dict_id=$("$SQL_FUN_BIN" list-object --kind text-search-dictionary --json |
>   jq -r '.[] | select(.resource_id ==
>     "text-search-dictionary:public.My%2EWords") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$dict_id" |
>   jq -c '[.resource_id, (.definition.attributes | .status, .value.template, .value.options.status)]'
["text-search-template:public.My%2ETemplate",null,["public","normalize"]]
["text-search-dictionary:public.My%2EWords","partial",["public","My.Template"],"not_retained"]
```

## Describe a listed cast

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> cat >> sqlfun.develop.sql <<'SQL'
> CREATE TYPE public."Cast.Source" AS ENUM ('one');
> CREATE TYPE public.cast_dest AS ENUM ('two');
> CREATE CAST (public."Cast.Source" AS public.cast_dest) WITH INOUT AS ASSIGNMENT;
> SQL
> cast_id=$("$SQL_FUN_BIN" list-object --kind cast --json |
>   jq -r '.[] | select(.resource_id ==
>     "cast:public.Cast%2ESource:public.cast_dest") | .resource_id')
> "$SQL_FUN_BIN" describe-object "$cast_id" |
>   jq -c '[.resource_id, (.definition.attributes.value | .context, .method.value.kind)]'
["cast:public.Cast%2ESource:public.cast_dest","assignment","in_out"]
```

## Follow a listed PostgreSQL rule to its parent

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> printf '%s\n' 'CREATE TABLE public."R.X" (id int4);
> CREATE RULE "r:i" AS ON INSERT TO public."R.X"
>   DO INSTEAD NOTHING;' >> sqlfun.develop.sql
> id=$("$SQL_FUN_BIN" list-object --kind rule --json |
>   jq -r '.[] | select(.resource_id == "rule:public.R%2EX:r%3Ai") |
>     .resource_id')
> "$SQL_FUN_BIN" describe-object "$id" |
>   jq -c '[.resource_id, (.definition.attributes.value |
>     .parent.resource_id, .event, .instead, .actions)]'
["rule:public.R%2EX:r%3Ai","table:public.R%2EX","insert",true,[]]
```

## Describe a listed PostgreSQL trigger

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> cat > sqlfun.develop.sql <<'SQL'
> CREATE TABLE public.entries(id int4);
> CREATE FUNCTION public.audit_row() RETURNS trigger
>   LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
> CREATE TRIGGER "log:id" AFTER INSERT ON public.entries
>   FOR EACH ROW EXECUTE FUNCTION public.audit_row('added');
> SQL
> id=$("$SQL_FUN_BIN" list-object --kind trigger --json | jq -r '.[0].resource_id')
> "$SQL_FUN_BIN" describe-object "$id" |
>   jq -c '[.resource_id, (.definition.attributes.value |
>     .timing, .granularity, .function.arguments)]'
["trigger:public.entries:public.log%3Aid","after","row",["added"]]
```

## Describe a listed builtin operator family

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> id=$("$SQL_FUN_BIN" list-object --schema-level builtin \
>   --kind operator-family --json |
>   jq -r '.[] | select(.resource_id ==
>     "operator-family:pg_catalog.integer_ops:btree") | .resource_id')
> "$SQL_FUN_BIN" describe-object --schema-level builtin "$id" |
>   jq -r '.resource_id, .definition.attributes.value.access_method,
>     (.definition.children.value | length)'
operator-family:pg_catalog.integer_ops:btree
btree
0
```

## Describe a listed builtin operator class

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> id=$("$SQL_FUN_BIN" list-object --schema-level builtin \
>   --kind operator-class --json |
>   jq -r '.[] | select(.resource_id ==
>     "operator-class:pg_catalog.int4_ops:btree") | .resource_id')
> "$SQL_FUN_BIN" describe-object --schema-level builtin "$id" |
>   jq -r '.resource_id, (.definition.attributes.value |
>     .family, .default, .storage)'
operator-class:pg_catalog.int4_ops:btree
operator-family:pg_catalog.integer_ops:btree
true
null
```

## Follow partition links in the effective schema

```scrut
$ cd "$SQL_FUN_API_FIXTURE/list-project"
> cat > sqlfun.develop.sql <<'SQL'
> CREATE TABLE public.events(id int4) PARTITION BY LIST(id);
> CREATE INDEX events_idx ON public.events(id);
> CREATE FUNCTION public.audit_row() RETURNS trigger
>   LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
> CREATE TRIGGER audit AFTER INSERT ON public.events
>   FOR EACH ROW EXECUTE FUNCTION public.audit_row();
> CREATE TABLE public.recent(id int4);
> ALTER TABLE public.events ATTACH PARTITION public.recent FOR VALUES IN (1);
> SQL
> "$SQL_FUN_BIN" describe-object table:public.events |
>   jq -c '.definition.children.value.links | [.partition_children, .inheritance_children]'
> "$SQL_FUN_BIN" describe-object table:public.recent |
>   jq -r '.definition.children.value.links.partition_parent'
> for id in index:public.recent_id_idx trigger:public.recent:public.audit; do
>   "$SQL_FUN_BIN" describe-object "$id" |
>     jq -r '.definition.attributes.value.partition_parent.resource_id'
> done
[["table:public.recent"],[]]
table:public.events
index:public.events_idx
trigger:public.events:public.audit
```
