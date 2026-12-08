# CREATE DOMAIN

## Overview

PostgreSQL domain analysis resolves the base type and explicit collation. The
declared domain remains a distinct named type. A valid definition can be used by
later type and member-access analysis.

```sql
CREATE DOMAIN public.item_label AS text;
```

The shared [type rules](../expressions/types-and-casts.md) determine how a
domain participates in conversions; [COLLATE](../expressions/collate.md) owns
declaration validation. A missing base or invalid declaration collation does not
establish a usable domain definition.

The schema catalog retains source locations for applied
`ALTER DOMAIN ... OWNER TO` statements in application order.
`ALTER DOMAIN ... RENAME TO` changes the domain's name in the schema
catalog. Existing references, including array references, follow the renamed
domain. Applied renames also appear in the domain's ALTER history.

Existing casts remain associated with the renamed declaration. A new type
created under the retired name does not inherit those casts.

## Dialect and engine-specific behavior

This is PostgreSQL domain metadata analysis. General domain-constraint analysis
remains incomplete ([#548](https://github.com/kazuk/sql-fun/issues/548));
retaining constraint syntax does not validate CHECK/default/runtime enforcement.
A type used only inside a domain CHECK expression is not listed as a catalog
dependency of the constraint.
PostgreSQL 18 constraint features are version-gated and can reach explicit
unimplemented boundaries. SQLite type-name syntax does not supply this
PostgreSQL domain model.

PostgreSQL `DROP DOMAIN` applies to the analyzed schema as described in
[Dropping types and domains](create-type.md#dropping-types-and-domains).

SQLite/Turso CREATE DOMAIN and DROP DOMAIN analysis remains unimplemented; see
the [statement support
inventory](../statements.md#unimplemented-sqlite-and-turso-statement-analysis).
These paths do not acquire PostgreSQL semantics from similarly named commands.

## Diagnostics

- [domain_base_type_not_found](../../diagnostics/domain_base_type_not_found.md):
  the requested domain base type cannot be resolved.
- [conflicting_creation](../../diagnostics/conflicting_creation.md): the
  requested domain identity conflicts with an existing type/object.
- [incompatible_engine_version](../../diagnostics/incompatible_engine_version.md):
  a checked declaration feature requires a later explicitly selected PostgreSQL
  version.

Declaration collations can emit their shared lookup and capability diagnostics.

## Catalog descriptions

The [Type description](../../cli/describe-object.md#types) includes the
resolved domain base, retained modifiers, and explicit collation. Its
attributes are partial because the catalog does not retain the full
DEFAULT, NOT NULL, and CHECK definitions
([#548](https://github.com/kazuk/sql-fun/issues/548)).
