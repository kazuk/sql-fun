# drop_sequence_extension_member

## Code and severity

Code: `drop_sequence_extension_member`. Severity: Error.

## When it is reported

A sequence belongs to an extension and is targeted by a direct DROP SEQUENCE
outside that extension.

## How to address it

Use the extension lifecycle to manage its member sequence.
