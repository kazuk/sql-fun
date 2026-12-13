# `invalid_oid_alias_literal`

A PostgreSQL cast to an OID alias has a malformed string literal or a numeric
OID string outside the unsigned 32-bit range.

For `regclass`, supply a relation name such as `'public.items'::regclass`.
For `regprocedure`, include the input types in parentheses, as in
`'public.lookup(integer)'::regprocedure`. Use empty parentheses for a routine
with no arguments. Double-quote identifier components inside the string when
they require quoting.

For `regoperator`, give both operand slots, such as
`'=(integer,integer)'::regoperator`. Use `NONE` for the left slot of a prefix
operator.
