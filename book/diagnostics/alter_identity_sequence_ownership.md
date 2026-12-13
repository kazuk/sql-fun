# alter_identity_sequence_ownership

## Code and severity

Code: `alter_identity_sequence_ownership`. Severity: Error.

## When it is reported

`ALTER SEQUENCE ... OWNED BY` targets a sequence generated for an identity
column. PostgreSQL rejects attempts to clear or reassign its dependency,
including reassignment to the current owning column.

## How to address it

Keep the sequence associated with its identity column. Use an ordinary
sequence when the ownership association needs to change independently.
