# drop_identity_sequence

## Code and severity

Code: `drop_identity_sequence`. Severity: Error.

## When it is reported

`DROP SEQUENCE` targets a sequence required by an identity column. PostgreSQL
rejects the drop with both `RESTRICT` and `CASCADE`.

## How to address it

Change the identity declaration on the owning column to remove the dependency.
