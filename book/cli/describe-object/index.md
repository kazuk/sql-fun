# Index

```sh
sql-fun describe-object 'index:public.items_idx'
```

For an attached partition index, `partition_parent` in the attributes
references its direct parent index. After detachment, the index remains on
the child table and this field is null.

For an `index:` resource ID, attributes report the indexed relation,
uniqueness, deferrability, owning constraint, retained predicate, and effective
catalog settings. The relation uses the same resource ID as `list-object`.
Settings include the retained access method, typed storage overrides, and
statistics targets with their index column numbers. An empty settings
collection means no overrides are recorded for that category.

The children contain ordered `keys` and `includes` lists. Entries distinguish
column names supplied by a constraint, bound column references, and expression
keys. Predicates and expression keys use the retained structured expression
representation. Attributes and children are marked `partial` because some
modifiers, including key collations and operator classes, are not included in
the description. The dependency list includes the current tablespace when it
is known. See
[CREATE INDEX](../../sql-analysis/statements/create-index.md#dialect-and-engine-specific-behavior).

The creation location points to the statement that established the index.
For a constraint-generated index, this can be a CREATE TABLE or ALTER TABLE
statement. The owning constraint is reported independently.
An unavailable creation location is marked `not_retained`.
Adopting an existing index with ALTER TABLE ADD CONSTRAINT USING INDEX is
tracked in [#1520](https://github.com/kazuk/sql-fun/issues/1520).

The ALTER list gives the locations of applied ALTER INDEX statements in
application order, including renames. A complete history with no alterations
is an empty list. An incomplete history is marked `partial` when some locations
are available and `not_retained` when none are available.

The dependency list reports direct catalog registrations. An ordinary index
lists referenced columns by owning relation and column name. An index with no
plain key or INCLUDE column also lists its relation, even when expressions
reference columns. A constraint-backed index lists the owning constraint.
Reverse references include registered foreign keys that use the index.
A `partial` list shows the retained references, and
`not_retained` indicates that there are no reportable registrations.
Neither status establishes that all relationships are known.

Check `relation.status` before following its object reference. The
`unique` and `deferrable` flags describe uniqueness and deferred checking.
The optional `owning_constraint` identifies the constraint and `predicate`
holds the filter expression when retained. In `settings`, `access_method`
names the method, `storage_parameters` maps names to tagged Integer,
Boolean, Real or Buffering values. For GiST, `Buffering` records the
requested build policy (`auto`, `on` or `off`). The `statistics_targets`
list pairs each `column`
number with its statistics `target`.

Each entry gives its `element` (ColumnName, BoundColumn or Expression),
optional explicit `declared_name` and effective `order` (Asc or Desc).

See the [shared response](../describe-object.md#reading-a-description) for
`Index` metadata states, source ranges and both relationship lists.
