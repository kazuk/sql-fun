# drop_extension_dependency

## Code and severity

Code: `drop_extension_dependency`. Severity: Error.

## When it is reported

A PostgreSQL DROP EXTENSION under RESTRICT would leave an object that depends
on a target extension or one of the objects being removed with it. RESTRICT
also applies when the statement omits a dependency clause.

## What analysis knows and does not know

The diagnostic identifies a dependent in the selected catalog. The statement
leaves all its targets visible.

## How to address it

Remove the dependency first, include a dependent extension in the same drop
list, or use CASCADE if you intend to remove the dependent and analysis
supports its removal.

## Example

With PostgreSQL 17–19 builtin catalogs and the bundled hstore extension loaded
into `public`, analyze a project schema containing a column of its type.

```sql
CREATE TABLE public.settings (options public.hstore);
DROP EXTENSION hstore;
```

## Related diagnostics

[drop_extension_unsupported_removal](drop_extension_unsupported_removal.md)
reports an action required by the drop that analysis cannot apply.
