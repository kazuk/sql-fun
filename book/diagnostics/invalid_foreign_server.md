# invalid_foreign_server

Code: `invalid_foreign_server`. Severity: Error.

A PostgreSQL `CREATE SERVER` declaration conflicts with an existing server
name, names a foreign-data wrapper absent from the analysis catalog, or repeats
an option name.

Use a unique server name, or add `IF NOT EXISTS` when the existing definition
should be preserved. Make the referenced wrapper available through an earlier
schema declaration or a selected extension. Specify each option once.
