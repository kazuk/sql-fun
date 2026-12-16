# alter_procedure_duplicate_attribute

## Code and severity

The error code is `alter_procedure_duplicate_attribute`.

## When it is reported

An `ALTER PROCEDURE` statement specifies `SECURITY` more than once, even if
both clauses specify the same value.

## What analysis knows and does not know

The procedure retains its previous security and configuration settings.

## How to address it

Keep a single `SECURITY DEFINER` or `SECURITY INVOKER` clause.

## Example

Given a procedure named `public.p` with no arguments, this statement fails.

```sql
ALTER PROCEDURE public.p() SECURITY INVOKER SECURITY DEFINER;
```

## Related diagnostics

[alter_function_duplicate_attribute](alter_function_duplicate_attribute.md)
covers repeated function attributes.
