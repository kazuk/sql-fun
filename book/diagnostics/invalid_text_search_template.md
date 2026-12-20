# invalid_text_search_template

Code: `invalid_text_search_template`. Severity: Error.

PostgreSQL text search template analysis reports this diagnostic for an
invalid schema or duplicate analyzed template name. Other causes include an
unknown option or
missing `LEXIZE`, or a callback that cannot be resolved with the required
signature. Check the [text search template declaration
rules](../sql-analysis/statements.md#postgresql-text-search-templates).
