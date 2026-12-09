# cross_database_drop_sequence

## Code and severity

Code: `cross_database_drop_sequence`. Severity: Error.

## When it is reported

A DROP SEQUENCE target specifies a database outside the selected catalog.

## How to address it

Use a name in the selected database, or select the database that contains the
sequence.
