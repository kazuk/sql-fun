# drop_type_dependency

## Code and severity

Code: `drop_type_dependency`. Severity: Error.

## When it is reported

A registered dependent would survive a DROP TYPE or DROP DOMAIN under RESTRICT.

## How to address it

Remove the dependency first. Use CASCADE when removal is intended and supported
for the dependent objects.
