# index_invalid_create_target

Code: `index_invalid_create_target`. Severity: Error.

The CREATE INDEX target resolves to a relation kind that PostgreSQL cannot
index, such as an ordinary view or a sequence. Check the target name and
search path. PostgreSQL accepts ordinary tables, partitioned tables, and
materialized views as index targets.
