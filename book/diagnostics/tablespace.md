# tablespace

Code: `tablespace`. Severity: Error.

Check the tablespace name and options in the statement. A new name must be
available and may not start with the reserved `pg_` prefix. An alteration or
drop normally requires an existing tablespace. Use `DROP TABLESPACE IF EXISTS`
when absence is allowed.
