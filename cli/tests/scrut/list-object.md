# Browse the current project schema

The bare command discovers the project and lists the dump's definitions across
kinds. The builtin integer type appears only when listing the builtin layer.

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
table:public.entries
type:public.entries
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
> "$SQL_FUN_BIN" describe-object table:public.missing 2>&1 |
> grep -o 'code: -32054, message: resource not found'
code: -32054, message: resource not found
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
