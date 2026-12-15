# invalid_text_search_configuration

Code: `invalid_text_search_configuration`. Severity: Error.

Supply one `PARSER` or `COPY` option in a PostgreSQL text search configuration
declaration. Check the target schema and make sure a `COPY` source is visible
at the point of declaration.

```sql
CREATE TEXT SEARCH CONFIGURATION public.custom (COPY = pg_catalog.english);
```

Analysis checks the syntax of a parser identifier only. PostgreSQL can still
reject an unknown parser when executing the declaration.
