# drop_procedure_dependency

## Code and severity

Code: `drop_procedure_dependency`. Severity: Error.

## When it is reported

A dependency prevents removal of a selected procedure. For example, an
extension requires a procedure that belongs to it.

## What analysis knows and does not know

Analysis checks recorded dependencies and leaves every target unchanged
when removal fails. It does not inspect procedure bodies.

## How to address it

Check extension membership. If the procedure should be independent, remove
it from the extension before dropping it. `CASCADE` alone cannot detach it.

## Example

Given an installed extension `ext` with member procedure `public.p()`, this
statement fails even with `CASCADE`.

```sql
DROP PROCEDURE public.p() CASCADE;
```

## Related diagnostics

[ownership_target_not_found](ownership_target_not_found.md) reports a missing
target.
