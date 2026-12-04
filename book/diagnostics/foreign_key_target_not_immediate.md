# foreign_key_target_not_immediate

Code: `foreign_key_target_not_immediate`. Severity: Error.

A PostgreSQL foreign key requires immediate uniqueness enforcement on the
referenced columns. An omitted column list requires a non-deferrable primary
key. An explicit list can also be supported by an eligible non-deferrable
unique constraint or unique index on those columns.
