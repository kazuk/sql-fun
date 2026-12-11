# drop_table_wrong_kind

## Code and severity

Code: `drop_table_wrong_kind`. Severity: Error.

## When it is reported

The visible relation exists but is a different kind from the DROP TABLE target.

## How to address it

Use the DROP statement for the visible object kind, or qualify the name of the
intended table.
