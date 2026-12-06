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
