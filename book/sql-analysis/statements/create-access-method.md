# CREATE ACCESS METHOD

sql-fun analyzes PostgreSQL `CREATE ACCESS METHOD` declarations for both
`TABLE` and `INDEX` methods. Schema and extension scripts register successful
declarations for later statements. Access-method names are database-wide.
A duplicate name, including one already used by a builtin or a method of the
other kind, reports a diagnostic and preserves the original registration.

sql-fun records the dependency on the handler name as written, including
any qualification. By design, schema analysis does not resolve this name to
a specific function or check its signature. PostgreSQL performs those checks
when you execute the declaration.

As a result, `DROP FUNCTION` analysis cannot detect this dependency.
`RESTRICT` does not block a drop on this basis, and `CASCADE` does not
remove the access method or its owning extension through the handler.
PostgreSQL can therefore reject a drop or remove additional objects.

An access method created by an extension script belongs to that extension.
You can attach an existing method with `ALTER EXTENSION ... ADD ACCESS METHOD`
and detach it with `ALTER EXTENSION ... DROP ACCESS METHOD`. Detaching a
method preserves its definition and the objects that use it. See
[DROP EXTENSION](drop-extension.md) for the effects of dropping the owning
extension.

If you use a builtin catalog extracted before access-method declarations
were included, regenerate it to make builtin methods available to lookup.
