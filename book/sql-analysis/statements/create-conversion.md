# CREATE CONVERSION

## PostgreSQL

A schema file or extension script can declare an encoding conversion using
a builtin or user-defined callback. You can reference the callback without
declaring it in the analysis catalog.

```sql
CREATE DEFAULT CONVERSION public.koi8_to_windows
    FOR 'KOI8R' TO 'WIN1251' FROM pg_catalog.koi8r_to_win1251;
```

Names are unique within their schema. Each schema also allows at most one
default for each ordered source and destination encoding pair. Encoding aliases
such as `KOI8R` and `KOI8-R` identify the same encoding. Nondefault conversions
can share an encoding pair. PostgreSQL 15–18 recognize `MULE_INTERNAL`.
PostgreSQL 19 removed it. A rejected declaration does not affect subsequent
statements.

`ALTER EXTENSION … ADD CONVERSION` attaches a conversion by name. An unqualified
name follows the search path. `ALTER EXTENSION … DROP CONVERSION` detaches it
and leaves its name and default slot occupied. Dropping the
[owning extension](drop-extension.md) removes the conversion and frees its slot.

A schema file containing `DROP CONVERSION` cannot currently be analyzed;
initialization fails instead of removing the conversion. This limitation is
tracked in [#2100](https://github.com/kazuk/sql-fun/issues/2100).

## Callback analysis

Analysis records the callback name as written, including any qualification,
as an opaque dependency. It does not resolve the name or check the callback's
argument and return types (its ABI). PostgreSQL checks the function signature
and privileges and calls the function to verify that it accepts the encoding
pair. A declaration accepted by analysis can therefore fail on the server.

Analysis does not match this dependency to a `DROP FUNCTION` target. Dropping
the callback or its owning extension does not trigger a `RESTRICT` conflict
or a `CASCADE` removal through this reference.
