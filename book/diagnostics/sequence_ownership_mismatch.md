# sequence_ownership_mismatch

## Code and severity

Code: `sequence_ownership_mismatch`. Severity: Error.

## When it is reported

A PostgreSQL CREATE SEQUENCE or ALTER SEQUENCE associates the sequence with
a column through OWNED BY. The sequence and owning relation have different
schemas or different known role owners. ALTER SEQUENCE OWNER TO also
reports this diagnostic when the requested role conflicts with the owning
view's known role owner.

## What analysis knows and does not know

The owning relation and column resolve in the selected catalog. Analysis checks
the role owners when the catalog identifies both roles.

## How to address it

Choose an owning column in the sequence's schema and with the same role
owner as the sequence. To transfer ownership of both a view and its
sequence, use ALTER VIEW OWNER TO. Use OWNED BY NONE for an independent
sequence.

## Example

In PostgreSQL 18, load schemas `app` and `other` and a table `app.items`
with column `id`. This declaration reports a schema mismatch.

```sql
CREATE SEQUENCE other.item_ids OWNED BY app.items.id;
```

Create the sequence in `app` when the intended owner is `app.items.id`.

## Related diagnostics

[table_not_found](table_not_found.md) reports a missing owning relation.
[column_not_found_in_table](column_not_found_in_table.md) reports a missing
column in a resolved relation.
