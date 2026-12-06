# base_type_invalid_definition

## Code and severity

Code: `base_type_invalid_definition`. Severity: Error.

## When it is reported

PostgreSQL analysis rejects a base type definition or an
`ALTER TYPE name SET (...)` statement. For example, the definition may
reference a missing `LIKE` source type, omit a required support-function
setting, or supply a malformed option value. A settings change may request a
storage strategy incompatible with the type's layout.

## What analysis knows and does not know

The diagnostic names the type and explains the missing prerequisite or invalid
option. Analysis uses the available type catalog to check referenced types and
storage changes. PostgreSQL validates the physical layout and support-function
signatures and enforces permissions at execution.

A rejected statement leaves the analysis catalog unchanged. If a rejected
definition was completing an existing shell, the shell remains available to
function declarations and can be completed by a later valid definition.

## How to address it

Declare the shell before completing the type, and supply names for both
`INPUT` and `OUTPUT`. If the declaration uses `LIKE`, make sure its source
type is already defined and visible in the search path, or qualify its name
with the schema. For `ALTER TYPE` storage changes, check whether the type's
layout and current storage strategy permit the requested change. See
[base type settings changes](../sql-analysis/statements/create-type.md#postgresql-base-type-settings-changes).

## Example

Analyze this statement with a PostgreSQL builtin catalog that includes base
type eligibility and storage metadata for `pg_catalog.int4`. The fixed-size
type requires `plain` storage, so the request for `extended` reports
`base_type_invalid_definition` and leaves the existing setting in place.

```sql
ALTER TYPE pg_catalog.int4 SET (STORAGE = extended);
```

## Related diagnostics

[invalid_function_signature](invalid_function_signature.md) reports a rejected
function declaration. [conflicting_creation](conflicting_creation.md) reports
a declaration that conflicts with an existing object identity.
