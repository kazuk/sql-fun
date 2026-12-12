# alter_sequence_wrong_kind

## Code and severity

Code: `alter_sequence_wrong_kind`. Severity: Error.

## When it is reported

The source name in `ALTER SEQUENCE ... RENAME TO` or
`ALTER SEQUENCE ... SET SCHEMA` resolves to a table or another kind of
relation. `IF EXISTS` still reports this error.

## How to address it

Qualify the intended sequence name if another relation shadows it, or use
the ALTER command for the resolved relation kind.
