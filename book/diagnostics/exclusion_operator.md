# exclusion_operator

Code: `exclusion_operator`. Severity: Error.

The operator in `WITH` must accept the key on both sides without a conversion
function and return a Boolean result. An ambiguous or missing overload also
prevents resolution.

Check the expression type and the operator signature. For example, use `&&`
with two ranges of the same type when testing range overlap.

See [CREATE TABLE](../sql-analysis/statements/create-table.md).
