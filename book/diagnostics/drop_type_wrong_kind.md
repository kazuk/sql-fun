# drop_type_wrong_kind

## Code and severity

Code: `drop_type_wrong_kind`. Severity: Error.

## When it is reported

DROP DOMAIN resolves a type other than a domain, or DROP TYPE targets a builtin
type, generated array, or relation row type.

## How to address it

Select an eligible type or use the drop command for the owning object.
