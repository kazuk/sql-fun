# drop_table_dependency

## Code and severity

Code: `drop_table_dependency`. Severity: Error.

## When it is reported

A registered dependent would survive the DROP TABLE under RESTRICT.

## How to address it

Remove the dependency first, or use CASCADE if you intend to remove all affected
dependents and analysis supports their removal.
