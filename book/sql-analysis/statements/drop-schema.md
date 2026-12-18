# DROP SCHEMA

## PostgreSQL

DROP SCHEMA removes schemas from the catalog used to analyze later statements.
Recreating a name starts a new definition with no previous owner, grants,
comments or dependencies.

```sql
CREATE SCHEMA app;
COMMENT ON SCHEMA app IS 'old';
DROP SCHEMA app;
CREATE SCHEMA app;
```

RESTRICT is the default. A schema containing a table, for example, cannot be
dropped with RESTRICT. CASCADE follows recorded dependencies, including those
outside the named schemas. Dropping a schema containing a table can also remove
a view in another schema that reads that table.

```sql
DROP SCHEMA IF EXISTS app, staging CASCADE;
```

Analysis considers all names together. Repeated names count once. IF EXISTS
skips absent names. If any required name is missing, a dependency blocks the
drop or a required removal cannot be applied, all targets remain unchanged.
CASCADE does not allow a direct drop of an extension member or a pinned system
schema.

## Diagnostics

- [drop_schema_missing](../../diagnostics/drop_schema_missing.md)
- [drop_schema_dependency](../../diagnostics/drop_schema_dependency.md)
- [drop_schema_unsupported_removal](../../diagnostics/drop_schema_unsupported_removal.md)
