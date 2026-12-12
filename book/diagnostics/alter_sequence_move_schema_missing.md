# alter_sequence_move_schema_missing

## Code and severity

Code: `alter_sequence_move_schema_missing`. Severity: Error.

## When it is reported

The schema named in `ALTER SEQUENCE ... SET SCHEMA` is absent from the
analysis catalog.

## How to address it

Include the destination schema before the move in the schema input.
