# Type

```sh
sql-fun describe-object 'type:public.color'
```

For a `type:` resource ID, `definition.attributes.value.form` identifies the
retained definition form. The separate `category` field gives the
PostgreSQL type category code when available. A catalog entry can carry a
category without a full definition of that form.

Enum labels and composite fields appear in declaration order under
`definition.children`. Composite fields and domains include resolved type
references with declaration modifiers and explicit collations where retained.
A relation row type refers to its generating relation. Builtin and base types
include retained physical and storage properties where available. Ownership
and privilege declarations reflect the recorded catalog data. Base type
options are only partially retained. Domain constraint definitions and
builtin structural children are reported as `not_retained`. See
[CREATE TYPE](../../sql-analysis/statements/create-type.md#catalog-descriptions)
and [CREATE DOMAIN](../../sql-analysis/statements/create-domain.md#catalog-descriptions).

Creation can point to the generating statement of a relation row type. A
builtin loaded without originating SQL has an `absent` creation location.
Type creation and applied ALTER locations are otherwise limited by catalog
retention. Retained direct references appear as partial dependencies. Composite
types report registered table and column uses as partial dependents.
Other reverse type dependencies are currently `not_retained`. Follow the work in
[#1462](https://github.com/kazuk/sql-fun/issues/1462),
[#1460](https://github.com/kazuk/sql-fun/issues/1460), and
[#1461](https://github.com/kazuk/sql-fun/issues/1461).

A builtin entry can include the recorded catalog name of its corresponding
array. An array catalog name is a SQL name and may have no separately listed
resource ID.

Read `owner` and `privilege_declarations` for recorded permissions.
Use the inner discriminator `attributes.value.form.form` to interpret
the remaining fields of the form object.

- `builtin` and `base` expose `properties`. The nullable `collatable`
  flag indicates collation support. Optional `layout` gives catalog
  `length`, `alignment` code and the `by_value` passing flag. Optional
  `storage` is plain, external, extended or main. Builtins can also give
  `alterable_base` (base alteration eligibility), `array_catalog_name`
  and an `element` type reference.
- `domain` gives the requested spelling `requested_base`, resolved
  `base_type` reference and explicit `collation` when available.
  A collation gives the `requested` name and nullable `resolved` name.
- `array` supplies its `element` type reference. For `relation_row`,
  `relation` names the source and `resource_id` identifies it if known.
- For `enum` and `composite`, read the matching child `form` and
  `labels` or `fields`. Each field has a `name`, optional resolved
  `sql_type`, requested spelling `requested_type`, nullable `not_null`
  flag and optional `collation` as above.
- `shell` and `implicit_composite` carry only the form tag.

Domain attributes are partial. Applied ALTER locations are unavailable.
Forms other than enum, composite, domain and builtin have absent children.
Array-qualified references are excluded from direct type dependencies
because the element ID would identify a different endpoint.

See the [shared response](../describe-object.md#reading-a-description) for
`Type` metadata states, source ranges and both relationship lists.
