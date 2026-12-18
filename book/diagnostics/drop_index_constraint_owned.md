# drop_index_constraint_owned

## Code and severity

Code: `drop_index_constraint_owned`. Severity: Error.

## When it is reported

A constraint owns the selected index, including an index adopted with USING INDEX.

## How to address it

If the constraint should also be removed, use ALTER TABLE DROP CONSTRAINT.

The entire [DROP INDEX](../sql-analysis/statements/drop-index.md) statement
leaves the schema unchanged.
