# `invalid_oid_alias_literal`

A PostgreSQL cast has a malformed `regclass` or `regprocedure` string
literal, or a numeric OID string outside the unsigned 32-bit range.

For `regclass`, supply a relation name such as `'public.items'::regclass`.
For `regprocedure`, include the input types in parentheses, as in
`'public.lookup(integer)'::regprocedure`. Use empty parentheses for a routine
with no arguments. Double-quote identifier components inside the string when
they require quoting.
