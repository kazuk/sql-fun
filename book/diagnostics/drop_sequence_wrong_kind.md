# drop_sequence_wrong_kind

## Code and severity

Code: `drop_sequence_wrong_kind`. Severity: Error.

## When it is reported

The name in DROP SEQUENCE resolves to a table or other relation instead of a
sequence. IF EXISTS still reports this error.

## How to address it

Qualify the intended sequence name or use the command for the resolved
relation kind.
