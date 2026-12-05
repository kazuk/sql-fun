# list-object

Run `sql-fun list-object` from a configured project to browse objects defined
by its schema dump without connecting to a database. The command uses the
project's ordinary configuration discovery, datasource selection, and schema
dump settings. Objects inherited from the builtin or extension layers are
excluded. Use `--schema-level builtin` to explore the extracted builtin layer.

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

Each result includes a SQL-qualified name and a resource ID. An overload may
also include a display hint. `--json` writes an array of records with
`qualified_name`, `display_hint`, and `resource_id`.
