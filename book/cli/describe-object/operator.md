# Operator

Copy the entire ID, including the encoded symbol and both operand slots.
For example, for a prefix `public.##` taking an integer, run

```sh
sql-fun list-object --kind operator
sql-fun describe-object 'operator:public.%23%23:!:pg_catalog.int4'
```

The `!` marks the missing operand. In the description, a null left operand
means prefix and a null right operand means postfix. Binary operators have
both operands. Check the result type and strictness for the selected overload.

Planner settings can include commutator and negator references, selectivity
estimators and hash or merge join flags. A null settings object or flag means
the information was unavailable. A false flag is a recorded value.
Operator source locations and ALTER history are unavailable. Direct dependency
lists can be incomplete and are unavailable for postfix operators.

Read `qualified_name`, the `left` and `right` type references,
`result_type` and the null-input propagation flag `strict`. Attributes
are partial and children absent. In `settings`, check the individual
metadata states of `commutator` and `negator` (object references) and
`restriction` and `join` (estimators). Each estimator gives its `name`
components and optional argument count `arity`. The nullable `hashes`
and `merges` flags indicate join support.

See the [shared response](../describe-object.md#reading-a-description) for
`Operator` metadata states, source ranges and both relationship lists.
