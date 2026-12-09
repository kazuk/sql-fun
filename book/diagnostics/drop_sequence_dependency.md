# drop_sequence_dependency

## Code and severity

Code: `drop_sequence_dependency`. Severity: Error.

## When it is reported

A dependent object, such as a bound column default, prevents DROP SEQUENCE
under RESTRICT.

## How to address it

Remove the dependency first, or use CASCADE if the dependent object should
also be removed.
