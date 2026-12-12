# CREATE ACCESS METHOD

sql-fun analyzes PostgreSQL `CREATE ACCESS METHOD` declarations for both
`TABLE` and `INDEX` methods. Schema and extension scripts register successful
declarations for later statements. Access-method names are database-wide.
A duplicate name, including one already used by a builtin or a method of the
other kind, reports a diagnostic and preserves the original registration.

sql-fun retains the handler name as written, including any qualification.
PostgreSQL resolves the handler and checks its signature when you execute
the declaration and calls the native handler when the method is used. Schema
analysis does not follow a `DROP FUNCTION ... CASCADE` through the handler to
the access method or its owning extension
([#1566](https://github.com/kazuk/sql-fun/issues/1566)).

An access method created by an extension script belongs to that extension.
You can attach an existing method with `ALTER EXTENSION ... ADD ACCESS METHOD`
and detach it with `ALTER EXTENSION ... DROP ACCESS METHOD`. Detaching a
method preserves its definition and the objects that use it. See
[DROP EXTENSION](drop-extension.md) for the effects of dropping the owning
extension.

If you use a builtin catalog extracted before access-method declarations
were included, regenerate it to make builtin methods available to lookup.
