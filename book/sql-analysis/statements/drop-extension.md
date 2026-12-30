# DROP EXTENSION

## PostgreSQL

Schema analysis removes a dropped extension from the catalog used by subsequent
statements. A later CREATE EXTENSION can reuse its name. Extension names are
database-wide, and the statement can list multiple names.

After a project drops an inherited extension, `describe-object` can still
return the inherited declaration for its old resource ID. See
[#1669](https://github.com/kazuk/sql-fun/issues/1669).

```sql
DROP EXTENSION IF EXISTS earthdistance, cube RESTRICT;
```

IF EXISTS skips absent extensions. An absent target without IF EXISTS prevents
the whole statement from taking effect. Repeating an extension name removes
that extension once.

RESTRICT is the default. It removes supported extension members and objects
owned by them. It rejects a drop when an external object requires one of the
objects being dropped. A dependency between extensions listed together does
not block the statement.

CASCADE also removes supported external dependents, including other extensions
that require a dropped extension. It can remove a column that uses a dropped
extension type while preserving the table and its remaining columns. When
analysis detects a required removal it cannot apply, it rejects the whole
statement.

An index marked with `ALTER INDEX ... DEPENDS ON EXTENSION` is removed with
the extension even under RESTRICT. If it backs a constraint that would
otherwise remain, RESTRICT rejects the drop and CASCADE removes the constraint
and index. A dependent attached
partition index can be removed only when its parent index or partition table
is removed in the same operation. See [ALTER INDEX](alter-index.md).

### Catalog coverage

Schema analysis applies the removal of members such as sequences, tables,
views, types, routines, casts, operators, operator classes, operator families,
collations and [event triggers](create-event-trigger.md).

Dropping an extension removes its transforms even with RESTRICT. Each
transform is identified by its type and language. A transform that shares
only the type or language with a removed member can still be used if its
own dependencies survive. To keep a transform, detach it first with
`ALTER EXTENSION … DROP TRANSFORM FOR … LANGUAGE …` and ensure its type,
language and conversion functions survive the drop. Offline analysis tracks
the type and language dependencies only. It cannot tell whether dropping
an extension removes a conversion function needed by a detached transform.

When an extension owns a collation, later statements can no longer resolve it
after a successful drop. RESTRICT rejects a drop if an external table column,
composite field, domain or stored view expression depends on the collation.
CASCADE removes those dependents, preserving unrelated columns of surviving
tables. It can also remove a table or view column default that references the
collation.
Use `ALTER EXTENSION … DROP COLLATION` to detach a collation before dropping
its extension if the collation and its dependents should remain. PostgreSQL
system-required collations such as `pg_catalog."C"` block extension removal.
An index with an explicit index-key collation may remain visible because
analysis does not fully bind those index modifiers ([#547][index-modifiers]).

An extension drop also removes its [encoding conversion members](create-conversion.md).
Detaching a conversion before dropping the extension preserves the conversion
and its default encoding pair.

Dropping an extension removes its member schemas. RESTRICT rejects the
drop if a schema contains an object outside the removal set. CASCADE also
removes those objects, their tracked dependents in other schemas and other
extensions installed in the removed schema. Recreating the schema leaves
the removed objects unavailable. A system-required schema such as
`pg_catalog` blocks the entire drop even with CASCADE.

A drop that would need to remove a dependent default on a
surviving view can be rejected ([#1197][views]).

Membership lookup includes collations from the loaded catalog and earlier
[CREATE COLLATION](collation.md) statements.

The drop also removes access methods that belong to the extension and the
operator families and classes that use those methods. RESTRICT rejects the
drop if an external table, materialized view, or index uses one of those
methods. CASCADE removes those dependent objects. Removing a dependent index
preserves its table unless the table is also scheduled for removal. The
drop is rejected if it would remove a system-required builtin access method.
If a dependent index backs an exclusion constraint, CASCADE also removes
that constraint.

An extension drop removes its [procedural language members](create-language.md).
RESTRICT rejects the drop if a function or procedure outside the removal
requires one of those languages. CASCADE removes the dependent routines. If
such a routine belongs to another extension, CASCADE removes that extension
as well. The language's handler routines survive unless they are scheduled
for removal through another dependency.
Use `ALTER EXTENSION … DROP LANGUAGE` before dropping the extension to
preserve the language and the routines that use it. System-required languages
such as `internal`, `c`, and `sql` can be extension members and prevent their
extension from being dropped.

An extension drop removes its [text search parser members](../statements.md#postgresql-text-search-parsers).
A callback survives if it is outside the removal. Use
`ALTER EXTENSION ... DROP TEXT SEARCH PARSER` before dropping the extension
to preserve the parser and its callback dependencies.
A parser name in a configuration declaration creates no dependency in
schema analysis.

Dropping an extension removes its member text search configurations.
A stored view referencing a member by name through `regconfig` blocks
`RESTRICT`. `CASCADE` removes the view as well. Detaching the configuration
with `ALTER EXTENSION ... DROP TEXT SEARCH CONFIGURATION` preserves both.
The system-required builtin `pg_catalog.simple` can be attached, but prevents
removal of its owning extension even with `CASCADE`.

An extension drop removes its text search templates. RESTRICT rejects the
drop if a dictionary outside the removal uses one of those templates.
CASCADE removes dependent dictionaries and their owning extensions, if any.
Template callbacks survive when they are outside the removal. Detach a
template with `ALTER EXTENSION ... DROP TEXT SEARCH TEMPLATE` before dropping
the extension to preserve the template and the dictionaries that use it.

### Diagnostics

- [extension_not_found](../../diagnostics/extension_not_found.md) reports an absent required target.
- [drop_extension_dependency](../../diagnostics/drop_extension_dependency.md) reports a dependency that blocks the drop.
- [drop_extension_unsupported_removal](../../diagnostics/drop_extension_unsupported_removal.md) reports a required catalog removal
  that analysis cannot apply.

[index-modifiers]: https://github.com/kazuk/sql-fun/issues/547
[views]: https://github.com/kazuk/sql-fun/issues/1197
