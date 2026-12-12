# alter_sequence_move_owned

## Code and severity

Code: `alter_sequence_move_owned`. Severity: Error.

## When it is reported

The source sequence belongs to a column. PostgreSQL rejects an independent
schema move for an owned sequence, including a request that names its
current schema.

## How to address it

Move the owning table if the table and its sequence belong in the new schema.
