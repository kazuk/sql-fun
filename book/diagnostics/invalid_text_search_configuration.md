# invalid_text_search_configuration

Code: `invalid_text_search_configuration`. Severity: Error.

Specify `PARSER` or `COPY` in a PostgreSQL text search configuration
declaration. Mixing the two is invalid. Check the target schema and make
sure every `COPY` source is visible at the point of declaration.

```sql
CREATE TEXT SEARCH CONFIGURATION public.custom (COPY = pg_catalog.english);
```

Analysis checks the syntax of a parser identifier only. PostgreSQL can still
reject an unknown parser when executing the declaration.

For mapping changes, check that the configuration and every dictionary are
visible. Use `ALTER MAPPING FOR ... WITH` to overwrite an existing mapping.
Use `DROP MAPPING IF EXISTS` if an absent mapping is acceptable.
