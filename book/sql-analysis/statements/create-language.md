# CREATE LANGUAGE

For PostgreSQL schema SQL, sql-fun analyzes language declarations that specify
`HANDLER`. The language name is database-wide. `INLINE` and `VALIDATOR` are
optional.

The callback names are retained as written, including qualification. sql-fun
does not resolve them or check that the routines exist, have the required
signatures, or satisfy PostgreSQL's internal ABI. Missing or unsuitable callbacks
do not prevent a language from being added to the analysis catalog. PostgreSQL
validates the callbacks when executing the declaration.

A successful declaration registers the language for later schema statements.
A second `CREATE LANGUAGE` for the same name reports an error.
`CREATE OR REPLACE LANGUAGE` can create a new entry or retain an existing
language's identity and ownership while accepting a new declaration.
A duplicate leaves the analysis catalog unchanged.

Use `ALTER EXTENSION … ADD LANGUAGE` to make a language in the analysis
catalog an extension member. [Dropping the extension](drop-extension.md)
can then remove the language and the routines that use it from the catalog
seen by later statements. `ALTER EXTENSION … DROP LANGUAGE` detaches the
language and preserves those routines. When replacing a routine that depends
on a cataloged language, specify a language available to analysis. If that
lookup fails, the previous routine and its dependencies remain in place.

Callback dependencies are recorded without resolving them to routines. A
`DROP FUNCTION` does not detect or propagate dependencies through these callback
references in the analysis catalog.

See [invalid_language_declaration](../../diagnostics/invalid_language_declaration.md)
for declaration errors.
