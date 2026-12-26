# exclusion_class

Code: `exclusion_class`. Severity: Error.

The exclusion key has no compatible operator class for the selected index
method. This can happen when the type has no default class or when an
explicit class expects a different type.

Check the type of the column or expression. Choose a class that accepts that
type and belongs to the method in `USING`.

See [CREATE TABLE](../sql-analysis/statements/create-table.md).
