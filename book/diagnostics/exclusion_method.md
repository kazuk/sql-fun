# exclusion_method

Code: `exclusion_method`. Severity: Error.

The selected index method cannot enforce an exclusion constraint. For
example, GIN cannot perform the individual tuple lookups that exclusion
requires.

Choose a method that supports both exclusion and the required operator
class. For range overlap, use GiST with `&&`.

See [CREATE TABLE](../sql-analysis/statements/create-table.md).
