# CREATE CONVERSION

## PostgreSQL

A schema file or extension script can declare an encoding conversion using a
function declared in the analysis catalog. The function must have the exact
argument types `integer, integer, cstring, internal, integer, boolean` and
return `integer`. The function name can be qualified or resolved through the
search path.

```sql
CREATE DEFAULT CONVERSION public.koi8_to_windows
    FOR 'KOI8R' TO 'WIN1251' FROM public.conversion_callback;
```

Names are unique within their schema. Each schema also allows at most one
default for each ordered source and destination encoding pair. Encoding aliases
such as `KOI8R` and `KOI8-R` identify the same encoding. Nondefault conversions
can share an encoding pair. PostgreSQL 15–18 recognize `MULE_INTERNAL`.
PostgreSQL 19 removed it. A rejected declaration does not affect subsequent
statements.

`ALTER EXTENSION … ADD CONVERSION` attaches a conversion by name. An unqualified
name follows the search path. `ALTER EXTENSION … DROP CONVERSION` detaches it
and leaves its name and default slot occupied. A [drop of its extension] or a
cascade that reaches its implementing function through the shared extension
removal path removes it and frees that slot. Direct `DROP FUNCTION` still
omits the conversion dependency from its removal checks ([#1185][drop-function]).

The shipped PostgreSQL builtin catalogs omit conversion callbacks such as
`pg_catalog.koi8r_to_win1251`. A declaration referencing one of these missing
overloads reports [invalid_conversion_declaration] ([#1570][builtin-callbacks]).
The analyzer checks the function signature statically. PostgreSQL also checks
privileges and calls the function to verify that it accepts the encoding pair.

[drop of its extension]: drop-extension.md
[invalid_conversion_declaration]: ../../diagnostics/invalid_conversion_declaration.md
[builtin-callbacks]: https://github.com/kazuk/sql-fun/issues/1570
[drop-function]: https://github.com/kazuk/sql-fun/issues/1185
