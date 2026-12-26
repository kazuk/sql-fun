# CREATE OPERATOR

PostgreSQL `CREATE OPERATOR` makes a binary or prefix operator available to
later statements. Specify `RIGHTARG` for a prefix operator and both
`LEFTARG` and `RIGHTARG` for a binary operator. The named implementation
function must already be declared with those exact input types. Both
`FUNCTION` and the historical spelling `PROCEDURE` name the implementation
function. A schema can hold multiple overloads of a token with distinct
operand types. The catalog records a dependency from the exact overload to
each user-defined operand or result type. For an array operand or result, the
dependency points to the generated array type. Removing the overload clears
these type dependencies.

```sql
CREATE OPERATOR public.%% (
    LEFTARG = integer,
    RIGHTARG = integer,
    FUNCTION = pg_catalog.int4pl
);

SELECT 1 OPERATOR(public.%%) 2;
```

A commutator or negator can refer to a later operator declaration. The
referenced operator becomes callable once its own declaration completes.
Completion preserves existing relationships. Related operators must return
the same type. These checks follow the corrected PostgreSQL rules, including
when analysis uses an older builtin bundle.
An invalid definition reports an
[`invalid_operator_declaration` diagnostic](../../diagnostics/invalid_operator_declaration.md)
and leaves the catalog unchanged.

After `ALTER SCHEMA … RENAME TO`, sql-fun can resolve an operator under
its new schema name while its commutator still refers to the old name.
This can also prevent a later `CREATE OPERATOR` from completing a
commutator declaration in the renamed schema. See
[issue #1940](https://github.com/kazuk/sql-fun/issues/1940).

sql-fun retains the `RESTRICT` and `JOIN` planner function names, including
schema qualification and quoted identifiers. Analysis accepts these options
when the functions are absent from the analysis catalog and skips checking
their PostgreSQL planner signatures. Follow
[issue #1150](https://github.com/kazuk/sql-fun/issues/1150) for bundled
extension initialization.
In the bundled `intarray` installation, `CREATE OPERATOR` cannot resolve
`_int4` as an operand type.

For a token defined in multiple schemas, qualify the operator with
`OPERATOR(schema.token)` to select its schema explicitly. Unqualified lookup
currently selects one schema's overloads for the token and operand count.
Cross-schema overload lookup is tracked in
[issue #797](https://github.com/kazuk/sql-fun/issues/797).

PostgreSQL permits set-returning implementation functions. sql-fun reports
those operator declarations as unsupported and does not register them.
Follow [issue #1218](https://github.com/kazuk/sql-fun/issues/1218).

## ALTER OPERATOR SET

`ALTER OPERATOR … SET (...)` updates the existing overload with the exact
operand types. For a prefix operator, specify `NONE` for the left operand.
An unqualified target uses the first matching signature on the search path.

`RESTRICT` and `JOIN` replace the corresponding planner function names.
Use `NONE` to clear a setting. Omitted settings retain their previous values.
As with `CREATE OPERATOR`, sql-fun retains the names without looking them up
in the analysis catalog.

PostgreSQL 17 and 18 also allow adding a `COMMUTATOR` or `NEGATOR` and enabling
`HASHES` or `MERGES`. Linking two operators updates the reciprocal
relationship. Related operators must return the same type. Repeating an
existing setting is allowed. Replacing an
existing link or disabling an enabled flag reports
[`invalid_operator_declaration`](../../diagnostics/invalid_operator_declaration.md)
and leaves the catalog unchanged. Builtin operators require a catalog bundle
that includes the initial planner settings to validate changes to these four
attributes.

## DROP OPERATOR

`DROP OPERATOR` removes the overload with the specified operand types. Use
`NONE` as the left operand of a prefix operator. For unqualified names, sql-fun
uses the first schema on the search path with the specified signature.
`IF EXISTS` skips missing targets. When any target fails validation, all
targets remain in the analysis catalog.

For resolved prefix and binary operator calls in view queries, including
`ANY` and `ALL` comparisons with arrays, `RESTRICT` rejects the drop.
`CASCADE` removes dependent views and indexes with a resolved operator in
an expression key or predicate. A dependent operator class also blocks
`RESTRICT` and is removed by `CASCADE`. A family entry that can be removed
independently is removed with its operator.

When a view column default, a table `CHECK` constraint, or the condition or
action of an ordinary rule uses the operator, `RESTRICT` (the default)
rejects the entire statement. `CASCADE` removes the dependent default,
constraint, or rule. The owning view or table survives unless it
independently depends on the dropped objects.

If [CREATE INDEX](create-index.md) selected a removed operator class,
`CASCADE` also removes the index and leaves its table in place. If the
index backs a PRIMARY KEY or UNIQUE constraint, the constraint is removed
as well, even when the constraint has no explicit name.

Rendering a parsed `DROP OPERATOR` statement to PostgreSQL preserves the target
order, operator names, operand types, `NONE`, and `IF EXISTS`. An omitted drop
behavior is rendered as `RESTRICT`.
