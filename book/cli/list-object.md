# list-object

Run `sql-fun list-object` from a configured project to browse objects defined
by its schema dump without connecting to a database. The command uses the
project's ordinary configuration discovery, datasource selection, and schema
dump settings. Most object kinds are listed from the selected layer. Catalog
updates can copy inherited overloads into that layer.
For example, a table rename can rewrite one function overload and copy its
unchanged siblings, which can also appear in the list. The layer visibility
rules are tracked in [#1398](https://github.com/kazuk/sql-fun/issues/1398). Use
`--schema-level builtin` to explore the extracted builtin layer.

```sh
sql-fun list-object
sql-fun list-object --kind table --kind view --schema public --name-prefix order
sql-fun list-object --schema-level builtin --kind function \
  --name-contains array --json
```

Repeat `--kind` to match any of the selected kinds. Omitting it matches all
supported kinds. `--name-prefix`, `--name-contains`, and `--schema` are literal,
case-sensitive filters that must all match when supplied. An explicit
datasource or schema file overrides the ordinary project selection.

Use `--kind tablespace` to list the effective PostgreSQL tablespace inventory,
including `pg_default`, `pg_global`, and user-defined tablespaces visible from
the selected layer. Tablespace names are unqualified, so omit `--schema`.

Use `--kind language` for procedural languages in this layer. Their names
are unqualified, so omit `--schema` when listing them.

Use `--kind collation` or `--kind conversion` to list those objects in the
selected layer.

Use `--kind text-search-parser` to list PostgreSQL text search parsers
declared in the selected schema layer.
Use `--kind text-search-configuration` to list configurations in that layer.

Each result includes a SQL-qualified name and a resource ID. An overload may
also include a display hint. `--json` writes an array of records with
`qualified_name`, `display_hint`, and `resource_id`.
