# cross_database_alter_sequence

## Code and severity

Code: `cross_database_alter_sequence`. Severity: Error.

## When it is reported

The source name in `ALTER SEQUENCE ... RENAME TO` or
`ALTER SEQUENCE ... SET SCHEMA` specifies a database outside the selected
catalog.

## How to address it

Analyze the statement with the intended database selected. Use a
schema-qualified source name for a sequence in the selected database.
