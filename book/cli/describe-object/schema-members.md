# Collations, conversions, and text search objects

Use `list-object` to find collations, conversions, text search parsers, and
text search configurations. Pass the returned resource ID to `describe-object`.

The description retains the qualified `name` as ordered identifier components.
Other attributes and source locations are unavailable. Direct dependencies and
dependents are reported when retained; the lists may be incomplete.

See [describe-object](../describe-object.md#reading-a-description) for metadata
statuses and relationship references.
