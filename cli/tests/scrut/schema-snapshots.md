# Assert a schema description and continue independent cases

```scrut
$ project="$SQL_FUN_API_FIXTURE/snapshot-project"
> mkdir "$project"
> sed 's/database.products/database.default/' \
>   "$SQL_FUN_API_FIXTURE/Cargo.toml" > "$project/Cargo.toml"
> printf 'CREATE TABLE public.entries(id int4);\n' > "$project/sqlfun.develop.sql"
> cd "$project"
> unset SQL_FUN_DATASOURCE SQL_FUN_SCHEMA SQL_FUN_SCHEMA_FILE
> export SQL_FUN_HOME="$SQL_FUN_API_FIXTURE/home"
> cat > snapshots.json <<'JSON'
> {
>   "schema_snapshots": [
>     {"name":"shape","resource_id":"table:public.entries","path":"$.definition.kind","expected":"Table"}
>   ]
> }
> JSON
> "$SQL_FUN_BIN" test snapshots.json --junit-xml pass.xml
PASS shape
1 cases: 1 passed, 0 failed or errored
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/snapshot-project"
> cat > mixed.json <<'JSON'
> {
>   "schema_snapshots": [
>     {"name":"wrong","resource_id":"table:public.entries","path":"$.definition.kind","expected":"View"},
>     {"name":"missing","resource_id":"table:public.entries","path":"$.missing","expected":null},
>     {"name":"multiple","resource_id":"table:public.entries","path":"$.*","expected":null},
>     {"name":"rpc","resource_id":"table:public.missing","path":"$","expected":null}
>   ],
>   "preconditions":{"required-table":{"exists":["table:public.entries"]}},
>   "cases":[
>     {"name":"independent","sql":"SELECT 1 AS value","expected":{"diagnostics":[],"columns":[{"name":"value","type":{"schema_name":"pg_catalog","local_name":"int4","is_array":false},"nullability":"not_null"}]}},
>     {"name":"guarded","sql":"SELECT 1 AS value","expected":{"diagnostics":[],"columns":[{"name":"value","type":{"schema_name":"pg_catalog","local_name":"int4","is_array":false},"nullability":"not_null"}]},"requires":["required-table"]}
>   ]
> }
> JSON
> status=0
> "$SQL_FUN_BIN" test mixed.json --junit-xml mixed.xml > mixed.out 2>&1 || status=$?
> printf 'exit %s\n' "$status"
> grep -E '^(PASS|FAIL|ERROR)' mixed.out | sort
exit 1
ERROR *rpc* (glob)
FAIL *missing* (glob)
FAIL *multiple* (glob)
FAIL *wrong* (glob)
PASS *guarded* (glob)
PASS *independent* (glob)
PASS precondition required-table
```

```scrut
$ cd "$SQL_FUN_API_FIXTURE/snapshot-project"
> grep -oE '<(failure|error)[ >]' mixed.xml | sort | uniq -c | awk '{print $1, $2}'
1 <error>
3 <failure>
```
