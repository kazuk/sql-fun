# exclusion_family

Code: `exclusion_family`. Severity: Error.

The selected operator class does not provide the comparison as a search
operator in its family. For example, the integer B-tree class cannot use `<>`
for exclusion.

Check the operator family for the key type and access method. Choose a class
that supports the intended comparison.

See [CREATE TABLE](../sql-analysis/statements/create-table.md).
