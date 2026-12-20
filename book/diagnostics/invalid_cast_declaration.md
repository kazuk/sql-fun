# invalid_cast_declaration

Schema analysis could not apply a PostgreSQL cast declaration or removal.

For `CREATE CAST`, check that both types and any referenced function are
already defined. Verify that the function or binary layout matches the specified
types, and that the directed cast has not already been declared.

For `DROP CAST`, check the source and target order and whether the cast still
exists. Use `IF EXISTS` when a migration may encounter a missing cast or type.
Casts required by the database system or registered as extension members
cannot be dropped directly.

See [DROP CAST](../sql-analysis/statements/create-cast.md#drop-cast).
