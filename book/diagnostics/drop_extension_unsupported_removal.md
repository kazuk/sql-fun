# drop_extension_unsupported_removal

## Code and severity

Code: `drop_extension_unsupported_removal`. Severity: Error.

## When it is reported

A PostgreSQL DROP EXTENSION requires removing an object whose registered
removal is unavailable for the selected catalog state.

## What analysis knows and does not know

Analysis found a required removal and leaves the whole statement unapplied.
PostgreSQL can support removals that the analyzer cannot yet apply.

## How to address it

Remove the blocking object explicitly first if sql-fun supports that operation.

## Example

For a PostgreSQL project catalog where dropping `reporting` reaches a default
on a surviving view whose removal is unsupported, this input illustrates the
diagnostic. The outcome depends on the catalog's view and extension membership.

```sql
DROP EXTENSION reporting CASCADE;
```

## Related diagnostics

[drop_extension_dependency](drop_extension_dependency.md) reports an external
dependency blocking RESTRICT. The [DROP EXTENSION reference](../sql-analysis/statements/drop-extension.md)
describes current catalog coverage.
