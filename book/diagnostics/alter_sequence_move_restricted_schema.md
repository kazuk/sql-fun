# alter_sequence_move_restricted_schema

## Code and severity

Code: `alter_sequence_move_restricted_schema`. Severity: Error.

## When it is reported

The source or destination of the move is a temporary or TOAST schema.

## How to address it

Choose an ordinary schema for the move. A sequence already in a restricted
schema keeps its existing name.
