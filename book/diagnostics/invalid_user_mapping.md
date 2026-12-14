# invalid_user_mapping

Code: `invalid_user_mapping`. Severity: Error.

Check the local role and foreign server in the
[user mapping](../sql-analysis/statements.md#postgresql-user-mappings).
Both must exist before creation. Specify each option name only once.
If the pair already has a mapping, use
`IF NOT EXISTS` to keep it. When dropping a mapping, check that the pair
exists or use `IF EXISTS` to skip a missing target.
