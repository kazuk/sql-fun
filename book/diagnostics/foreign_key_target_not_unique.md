# foreign_key_target_not_unique

Code: `foreign_key_target_not_unique`. Severity: Error.

The referenced columns of a PostgreSQL foreign key must match an eligible
primary key, unique constraint, or unique index. A partial index or an index
whose key contains expressions does not establish uniqueness for a foreign-key
reference to those columns.
