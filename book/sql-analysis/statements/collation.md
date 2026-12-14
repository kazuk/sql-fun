# CREATE and DROP COLLATION

In PostgreSQL schema files, declare a collation before referring to it in
[COLLATE](../expressions/collate.md) or adding it to an extension.

```sql
CREATE COLLATION public.original (locale = 'C');
CREATE COLLATION public.copied FROM public.original;
DROP COLLATION public.original;
CREATE TABLE public.items (id integer, label text COLLATE public.copied);
DROP COLLATION public.copied CASCADE;
```

## CREATE COLLATION

An unqualified declaration uses the creation schema. Unqualified references
use the search path. A copy has its own name and survives removal of its
source. You cannot copy the database default collation. With
`IF NOT EXISTS`, an existing definition stays unchanged. The source of
a copy must still resolve.

A collation created by an extension script belongs to that extension.
An existing collation skipped by `IF NOT EXISTS` keeps its original ownership.

`DETERMINISTIC` accepts `true`, `false`, `on`, `off`, and the integers `1` and `0`.
A bare `DETERMINISTIC` means true. Quoted digits such as `'0'` are strings and
are rejected as Boolean settings.

Use `LOCALE` or, for libc, supply both `LC_COLLATE` and `LC_CTYPE`.
Only ICU accepts `DETERMINISTIC = false` and `RULES` (PostgreSQL 16 onward).
The builtin provider requires PostgreSQL 17 or later. Analysis checks
conflicting and repeated options and uses available catalog encoding metadata
for lookup. It retains provider, locale, determinism, rules and version
information without checking whether the PostgreSQL host supports that
encoding, has the locale installed, or can run the specified ICU rules.
Analysis does not inspect ICU or libc versions or guarantee that PostgreSQL
can create the collation or sort values with it.

## DROP COLLATION

`RESTRICT` is the default. A recorded dependency blocks removal unless
`CASCADE` allows its removal. In the example, the table and `id` survive
while `label` is removed. Explicit index-key collation dependencies remain
[untracked](https://github.com/kazuk/sql-fun/issues/547).

Use `IF EXISTS` to skip missing names. A rejected multi-name drop leaves
all targets intact. System-required collations are protected. Detach an
extension member with `ALTER EXTENSION ... DROP COLLATION` before dropping
it directly, or see [DROP EXTENSION](drop-extension.md) for removal with
its owner.
