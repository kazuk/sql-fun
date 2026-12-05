# SQL test suite lint expectations

A fresh context uses the explicitly selected project's deprecated lint rules.
A query with a failed assertion can still satisfy an expectation through a
reference observed during analysis.

```scrut
$ fixture="$SQL_FUN_API_FIXTURE"
> cp "$fixture/Cargo.toml" "$fixture/lint-project.toml"
> printf '\nlint_configuration = "suite-lint.toml"\n' >> "$fixture/lint-project.toml"
> cat > "$fixture/suite-lint.toml" <<'TOML'
> [[lint.deprecated]]
> kind = "table"
> name = ["public", "legacy_items"]
> expect = true
> TOML
> echo 'CREATE TABLE public.legacy_items (id int4 NOT NULL);' > "$fixture/lint-schema.sql"
> cat > "$fixture/lint-suites.json" <<'JSON'
> {
>   "met": [{"name":"reference","sql":"SELECT id FROM legacy_items","expected":{"diagnostics":["deprecated"],"columns":[{"name":"id","type":{"schema_name":"pg_catalog","local_name":"int4","is_array":false},"nullability":"not_null"}]}}],
>   "failed": [{"name":"reference","sql":"SELECT id FROM legacy_items","expected":[]}],
>   "unmet": [{"name":"literal","sql":"SELECT 1 AS value","expected":{"diagnostics":[],"columns":[{"name":"value","type":{"schema_name":"pg_catalog","local_name":"int4","is_array":false},"nullability":"not_null"}]}}]
> }
> JSON
> function lint_suite() {
>   SQL_FUN_HOME="$fixture/home" "$SQL_FUN_BIN" --term-color never \
>     --metadata-file "$fixture/lint-project.toml" --datasource products \
>     --schema-file "$fixture/lint-schema.sql" \
>     test "$fixture/lint-suites.json#$.$1" \
>     --junit-xml "$fixture/$1-lint.xml" \
>     > "$fixture/$1-lint.out" 2> "$fixture/$1-lint.err"
> }
> lint_suite met
```

```scrut
$ lint_suite failed
[1]
```

```scrut
$ lint_suite unmet
[1]
```

```scrut
$ grep -Fx '1 cases: 1 passed, 0 failed or errored' \
>   "$fixture/met-lint.out" "$fixture/unmet-lint.out" | sed "s|$fixture/||"
> grep -Fx '1 cases: 0 passed, 1 failed or errored' "$fixture/failed-lint.out"
> ! grep -F 'lint expectations' "$fixture/met-lint.xml" "$fixture/failed-lint.xml"
> grep -Fx 'FAIL lint expectations (datasource products)' "$fixture/unmet-lint.out"
> grep -o 'tests="1" failures="[01]" errors="0"' "$fixture/unmet-lint.xml"
met-lint.out:1 cases: 1 passed, 0 failed or errored
unmet-lint.out:1 cases: 1 passed, 0 failed or errored
1 cases: 0 passed, 1 failed or errored
FAIL lint expectations (datasource products)
tests="1" failures="0" errors="0"
tests="1" failures="1" errors="0"
```
